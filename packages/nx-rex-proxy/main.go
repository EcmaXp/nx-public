package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"log"
	"mime"
	"net"
	"net/http"
	"net/http/httputil"
	"net/netip"
	"net/url"
	"os/exec"
	"os/signal"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

const (
	loginHeader  = "Tailscale-User-Login"
	funnelHeader = "Tailscale-Funnel-Request"
	callerHeader = "X-Forwarded-For"
	originHeader = "Origin"
	siteHeader   = "Sec-Fetch-Site"
	cliTimeout   = 30 * time.Second
	offTimeout   = 10 * time.Second

	socketBufferSize = 1 << 20
)

var (
	retryInterval = 5 * time.Second
	watchInterval = 30 * time.Second
)

var tailnetAddresses = []netip.Prefix{
	netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("fd7a:115c:a1e0::/48"),
}

var untrustedHeaderPrefixes = []string{"tailscale-", "x-forwarded-", "x-rex-"}

var untrustedHeaders = map[string]bool{"forwarded": true, "x-real-ip": true}

func isUntrusted(header string) bool {
	lower := strings.ToLower(header)
	if untrustedHeaders[lower] {
		return true
	}
	for _, prefix := range untrustedHeaderPrefixes {
		if strings.HasPrefix(lower, prefix) {
			return true
		}
	}
	return false
}

func withoutToken(u *url.URL, token string) (*url.URL, bool) {
	segment, rest, _ := strings.Cut(strings.TrimPrefix(u.Path, "/"), "/")
	if token == "" || subtle.ConstantTimeCompare([]byte(segment), []byte(token)) != 1 {
		return nil, false
	}
	stripped := *u
	stripped.Path = "/" + rest
	stripped.RawPath = ""
	if u.RawPath != "" {
		_, rawRest, _ := strings.Cut(strings.TrimPrefix(u.RawPath, "/"), "/")
		stripped.RawPath = "/" + rawRest
	}
	return &stripped, true
}

type admission struct {
	owner   string
	self    []netip.Addr
	origins []string
}

func (a admission) denial(r *http.Request) string {
	if len(r.Header.Values(funnelHeader)) > 0 {
		return "Funnel requests are not accepted"
	}
	if reason := a.callerDenial(r.Header.Values(callerHeader)); reason != "" {
		return reason
	}
	logins := r.Header.Values(loginHeader)
	if len(logins) != 1 || logins[0] == "" {
		return "Tailscale Serve named no single user, as it does for a tagged device"
	}
	if login, err := new(mime.WordDecoder).DecodeHeader(logins[0]); err != nil || login != a.owner {
		return fmt.Sprintf("Tailscale user %q does not own this node", logins[0])
	}
	return a.originDenial(r)
}

func (a admission) callerDenial(callers []string) string {
	if len(callers) != 1 {
		return "Tailscale Serve named no single caller address"
	}
	caller, err := netip.ParseAddr(strings.TrimSpace(callers[0]))
	if err != nil {
		return fmt.Sprintf("caller address %q is not an address", callers[0])
	}
	caller = caller.Unmap()
	inTailnet := slices.ContainsFunc(tailnetAddresses, func(prefix netip.Prefix) bool { return prefix.Contains(caller) })
	if !inTailnet {
		return fmt.Sprintf("caller address %s is not a tailnet address", caller)
	}
	if slices.Contains(a.self, caller) {
		return "the caller is this node itself, where programs use the Rex socket"
	}
	return ""
}

func (a admission) originDenial(r *http.Request) string {
	origins := r.Header.Values(originHeader)
	if len(origins) == 0 {
		if site := r.Header.Get(siteHeader); site != "" && site != "same-origin" && site != "none" {
			return "a browser sent this request from another site"
		}
		return ""
	}
	if len(origins) > 1 {
		return "the request names more than one web origin"
	}
	if slices.Contains(a.origins, origins[0]) {
		return ""
	}
	if origin, err := url.Parse(origins[0]); err == nil && origin.Scheme == "https" && strings.EqualFold(origin.Host, r.Host) {
		return ""
	}
	return fmt.Sprintf("web origin %q is not allowed", origins[0])
}

type changeLog struct {
	mu   sync.Mutex
	last string
}

func (c *changeLog) print(said string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if said != c.last {
		log.Print(said)
		c.last = said
	}
}

func newHandler(token string, admit admission, rex http.RoundTripper) http.Handler {
	denials := new(changeLog)
	proxy := &httputil.ReverseProxy{
		Transport:     rex,
		FlushInterval: -1,
		Rewrite: func(pr *httputil.ProxyRequest) {
			pr.Out.URL.Scheme = "http"
			pr.Out.URL.Host = "rex"
			for header := range pr.Out.Header {
				if isUntrusted(header) {
					pr.Out.Header.Del(header)
				}
			}
		},
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		stripped, ok := withoutToken(r.URL, token)
		if !ok {
			http.NotFound(w, r)
			return
		}
		if reason := admit.denial(r); reason != "" {
			denials.print("denied a request: " + reason)
			http.Error(w, "forbidden: "+reason, http.StatusForbidden)
			return
		}
		forwarded := new(http.Request)
		*forwarded = *r
		forwarded.URL = stripped
		proxy.ServeHTTP(w, forwarded)
	})
}

func withSocketBuffers(conn net.Conn) {
	if unix, ok := conn.(*net.UnixConn); ok {
		unix.SetReadBuffer(socketBufferSize)
		unix.SetWriteBuffer(socketBufferSize)
	}
}

func rexTransport(socket string) *http.Transport {
	return &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			conn, err := new(net.Dialer).DialContext(ctx, "unix", socket)
			withSocketBuffers(conn)
			return conn, err
		},
		DisableCompression: true,
		IdleConnTimeout:    90 * time.Second,
	}
}

type tailscaleStatus struct {
	BackendState string
	Self         struct {
		UserID       int64
		Tags         []string
		TailscaleIPs []netip.Addr
	}
	User map[string]struct{ LoginName string }
}

func nodeOwner(statusJSON []byte) (string, []netip.Addr, error) {
	var status tailscaleStatus
	if err := json.Unmarshal(statusJSON, &status); err != nil {
		return "", nil, fmt.Errorf("reading tailscale status: %w", err)
	}
	if status.BackendState != "Running" {
		return "", nil, fmt.Errorf("tailscale is %q, not running", status.BackendState)
	}
	if len(status.Self.Tags) > 0 {
		return "", nil, fmt.Errorf("this node is tagged (%s), so it has no owner", strings.Join(status.Self.Tags, ", "))
	}
	login := status.User[strconv.FormatInt(status.Self.UserID, 10)].LoginName
	if login == "" {
		return "", nil, errors.New("tailscale status names no login for the user of this node")
	}
	if len(status.Self.TailscaleIPs) == 0 {
		return "", nil, errors.New("tailscale status names no address for this node")
	}
	return login, status.Self.TailscaleIPs, nil
}

type serveStatus struct {
	Web map[string]struct {
		Handlers map[string]struct{ Proxy string }
	}
}

func servesTarget(statusJSON []byte, target string) bool {
	var status serveStatus
	if json.Unmarshal(statusJSON, &status) != nil {
		return false
	}
	for _, site := range status.Web {
		for _, handler := range site.Handlers {
			if handler.Proxy == target {
				return true
			}
		}
	}
	return false
}

func tailscale(ctx context.Context, cli string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(ctx, cliTimeout)
	defer cancel()
	var stdout, stderr bytes.Buffer
	cmd := exec.CommandContext(ctx, cli, args...)
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		said := strings.TrimSpace(stderr.String())
		if said == "" {
			said = strings.TrimSpace(stdout.String())
		}
		return nil, fmt.Errorf("tailscale %s: %w: %s", args[0], err, said)
	}
	return stdout.Bytes(), nil
}

func nodeIdentity(ctx context.Context, cli string) (string, []netip.Addr, error) {
	status, err := tailscale(ctx, cli, "status", "--json", "--peers=false")
	if err != nil {
		return "", nil, err
	}
	return nodeOwner(status)
}

func sameAddresses(a, b []netip.Addr) bool {
	distinct := func(addresses []netip.Addr) []netip.Addr {
		sorted := slices.Clone(addresses)
		slices.SortFunc(sorted, netip.Addr.Compare)
		return slices.Compact(sorted)
	}
	return slices.Equal(distinct(a), distinct(b))
}

func retry(ctx context.Context, attempt func() error) error {
	last := ""
	for {
		err := attempt()
		if err == nil {
			return nil
		}
		if said := err.Error(); said != last {
			log.Printf("%s (retrying every %s)", said, retryInterval)
			last = said
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(retryInterval):
		}
	}
}

func newToken() (string, error) {
	raw := make([]byte, 32)
	if _, err := rand.Read(raw); err != nil {
		return "", err
	}
	return hex.EncodeToString(raw), nil
}

func run(ctx context.Context, rexSocket, cli string, httpsPort int, origins []string) error {
	admit := admission{origins: origins}
	if err := retry(ctx, func() (err error) {
		admit.owner, admit.self, err = nodeIdentity(ctx, cli)
		return err
	}); err != nil {
		return err
	}

	token, err := newToken()
	if err != nil {
		return err
	}
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return err
	}
	server := &http.Server{
		Handler:           newHandler(token, admit, rexTransport(rexSocket)),
		ReadHeaderTimeout: 10 * time.Second,
	}
	defer server.Close()
	stopped := make(chan error, 1)
	go func() { stopped <- server.Serve(listener) }()

	port := listener.Addr().(*net.TCPAddr).Port
	servePort := fmt.Sprintf("--https=%d", httpsPort)
	target := fmt.Sprintf("http://127.0.0.1:%d/%s", port, token)
	redact := strings.NewReplacer(token, "<token>")
	register := func() error {
		if _, err := tailscale(ctx, cli, "serve", "--bg", "--yes", servePort, target); err != nil {
			return errors.New(redact.Replace(err.Error()))
		}
		return nil
	}
	defer func() {
		off, cancel := context.WithTimeout(context.Background(), offTimeout)
		defer cancel()
		if _, err := tailscale(off, cli, "serve", servePort, "off"); err != nil {
			log.Print(err)
		}
	}()
	if err := retry(ctx, register); err != nil {
		return err
	}
	log.Printf("serving Rex to %s on tailnet HTTPS port %d through 127.0.0.1:%d", admit.owner, httpsPort, port)

	watch := time.NewTicker(watchInterval)
	defer watch.Stop()
	problems := new(changeLog)
	for {
		select {
		case <-ctx.Done():
			return nil
		case err := <-stopped:
			return err
		case <-watch.C:
			status, err := tailscale(ctx, cli, "serve", "status", "--json")
			if err == nil && !servesTarget(status, target) {
				log.Print("Tailscale Serve lost the entry for Rex, so it is registered again")
				err = register()
			}
			owner, self, identityErr := nodeIdentity(ctx, cli)
			if err = errors.Join(err, identityErr); err != nil {
				problems.print(err.Error())
			}
			if identityErr == nil && (owner != admit.owner || !sameAddresses(self, admit.self)) {
				return errors.New("tailscale identity changed, restarting for a new token")
			}
		}
	}
}

func main() {
	rexSocket := flag.String("rex-socket", "", "path of the Rex server's Unix socket")
	cli := flag.String("tailscale", "tailscale", "path of the tailscale CLI")
	httpsPort := flag.Int("https-port", 7297, "tailnet HTTPS port that Tailscale Serve exposes")
	var origins []string
	flag.Func("allow-origin", "web origin that may call Rex from a browser, besides the proxy's own (repeatable)", func(origin string) error {
		origins = append(origins, origin)
		return nil
	})
	flag.Parse()
	if *rexSocket == "" {
		log.Fatal("--rex-socket is required")
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, *rexSocket, *cli, *httpsPort, origins); err != nil && !errors.Is(err, context.Canceled) {
		log.Fatal(err)
	}
}
