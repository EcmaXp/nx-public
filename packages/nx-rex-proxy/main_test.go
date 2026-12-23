package main

import (
	"bufio"
	"bytes"
	"context"
	"fmt"
	"io"
	"log"
	"math/rand/v2"
	"mime"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

const (
	testToken  = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
	testOwner  = "owner@example.com"
	testCaller = "100.64.0.9"
	testSelf   = "100.64.0.1"
	testOrigin = "https://app.example"
)

var testAdmission = admission{
	owner:   testOwner,
	self:    []netip.Addr{netip.MustParseAddr(testSelf), netip.MustParseAddr("fd7a:115c:a1e0::1")},
	origins: []string{testOrigin},
}

func asOwner(more ...string) []string {
	return append([]string{loginHeader, testOwner, callerHeader, testCaller}, more...)
}

type fakeRex struct {
	mu   sync.Mutex
	seen []*http.Request
}

func (rex *fakeRex) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	rex.mu.Lock()
	rex.seen = append(rex.seen, r)
	rex.mu.Unlock()
	fmt.Fprint(w, "from rex")
}

func (rex *fakeRex) requests() []*http.Request {
	rex.mu.Lock()
	defer rex.mu.Unlock()
	return append([]*http.Request(nil), rex.seen...)
}

func startRex(t testing.TB, rex http.Handler) string {
	t.Helper()
	dir, err := os.MkdirTemp("", "rex")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	socket := filepath.Join(dir, "s")
	listener, err := net.Listen("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	backend := httptest.NewUnstartedServer(rex)
	backend.Listener.Close()
	backend.Listener = listener
	backend.Start()
	t.Cleanup(backend.Close)
	return socket
}

func startProxyTo(t testing.TB, socket string) string {
	t.Helper()
	proxy := httptest.NewServer(newHandler(testToken, testAdmission, rexTransport(socket)))
	t.Cleanup(proxy.Close)
	return proxy.URL
}

func startProxy(t testing.TB, rex http.Handler) string {
	t.Helper()
	return startProxyTo(t, startRex(t, rex))
}

func get(t *testing.T, target string, headers []string) (int, string) {
	t.Helper()
	request, err := http.NewRequest(http.MethodGet, target, nil)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i+1 < len(headers); i += 2 {
		request.Header.Add(headers[i], headers[i+1])
	}
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer response.Body.Close()
	body, err := io.ReadAll(response.Body)
	if err != nil {
		t.Fatal(err)
	}
	return response.StatusCode, string(body)
}

func tunnelRex(serve func(conn net.Conn, stream *bufio.ReadWriter, r *http.Request)) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, stream, err := w.(http.Hijacker).Hijack()
		if err != nil {
			return
		}
		defer conn.Close()
		stream.WriteString("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n")
		stream.Flush()
		serve(conn, stream, r)
	})
}

func upgrade(t testing.TB, conn net.Conn, reader *bufio.Reader, target string) {
	t.Helper()
	fmt.Fprintf(conn, "GET %s HTTP/1.1\r\nHost: host\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n%s: %s\r\n%s: %s\r\n\r\n", target, loginHeader, testOwner, callerHeader, testCaller)
	response, err := http.ReadResponse(reader, nil)
	if err != nil || response.StatusCode != http.StatusSwitchingProtocols {
		t.Fatalf("upgrade failed: %v %v", response, err)
	}
}

func dial(t testing.TB, proxy string) (net.Conn, *bufio.Reader) {
	t.Helper()
	conn, err := net.Dial("tcp", strings.TrimPrefix(proxy, "http://"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	conn.SetDeadline(time.Now().Add(10 * time.Second))
	return conn, bufio.NewReader(conn)
}

func expectRefused(t *testing.T, want int, path string, headers []string) {
	t.Helper()
	rex := new(fakeRex)
	proxy := startProxy(t, rex)
	if got, _ := get(t, proxy+path, headers); got != want {
		t.Errorf("status = %d, want %d for %v", got, want, headers)
	}
	if reached := len(rex.requests()); reached != 0 {
		t.Errorf("%d requests reached Rex, want none", reached)
	}
}

func expectAdmitted(t *testing.T, headers func(proxy string) []string) {
	t.Helper()
	rex := new(fakeRex)
	proxy := startProxy(t, rex)
	if got, _ := get(t, proxy+"/"+testToken+"/api/control", headers(proxy)); got != http.StatusOK {
		t.Errorf("status = %d, want 200", got)
	}
	if reached := len(rex.requests()); reached != 1 {
		t.Errorf("%d requests reached Rex, want 1", reached)
	}
}

func Test_a_request_without_the_serve_token_is_not_found(t *testing.T) {
	expectRefused(t, http.StatusNotFound, "/api/control", nil)
}

func Test_a_forged_owner_header_without_the_token_is_not_found(t *testing.T) {
	expectRefused(t, http.StatusNotFound, "/api/control", asOwner())
	expectRefused(t, http.StatusNotFound, "/"+testToken[:63]+"0/api/control", asOwner())
}

func Test_a_request_from_the_owner_reaches_rex_with_the_token_stripped(t *testing.T) {
	rex := new(fakeRex)
	proxy := startProxy(t, rex)
	status, body := get(t, proxy+"/"+testToken+"/api/blocks?follow=1", asOwner())
	if status != http.StatusOK || body != "from rex" {
		t.Fatalf("got %d %q, want 200 from rex", status, body)
	}
	reached := rex.requests()
	if len(reached) != 1 {
		t.Fatalf("%d requests reached Rex, want 1", len(reached))
	}
	if got := reached[0].URL.RequestURI(); got != "/api/blocks?follow=1" {
		t.Errorf("Rex saw %q, want /api/blocks?follow=1", got)
	}
}

func Test_a_request_for_the_bare_token_reaches_the_root_of_rex(t *testing.T) {
	rex := new(fakeRex)
	proxy := startProxy(t, rex)
	if status, _ := get(t, proxy+"/"+testToken, asOwner()); status != http.StatusOK {
		t.Fatalf("status = %d, want 200", status)
	}
	if got := rex.requests()[0].URL.Path; got != "/" {
		t.Errorf("Rex saw %q, want /", got)
	}
}

func Test_a_request_from_another_tailnet_user_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", []string{loginHeader, "other@example.com", callerHeader, testCaller})
}

func Test_a_request_without_an_identity_header_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", []string{callerHeader, testCaller})
}

func Test_a_repeated_login_header_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(loginHeader, testOwner))
}

func Test_a_funnel_request_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(funnelHeader, "?1"))
}

func Test_a_request_from_this_node_itself_is_forbidden(t *testing.T) {
	for _, self := range []string{testSelf, "fd7a:115c:a1e0::1", "::ffff:" + testSelf} {
		expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", []string{loginHeader, testOwner, callerHeader, self})
	}
}

func Test_a_request_without_one_tailnet_caller_address_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", []string{loginHeader, testOwner})
	for _, caller := range []string{"127.0.0.1", "192.168.0.10", "::1", "not an address", testCaller + ", " + testCaller} {
		expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", []string{loginHeader, testOwner, callerHeader, caller})
	}
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(callerHeader, testCaller))
}

func Test_a_lookalike_of_the_owner_login_is_forbidden(t *testing.T) {
	admit := admission{owner: "kim@example.com"}
	for _, login := range []string{"Kim@example.com", mime.QEncoding.Encode("utf-8", "\xe2\x84\xaaim@example.com")} {
		request := httptest.NewRequest(http.MethodGet, "/", nil)
		request.Header.Set(callerHeader, testCaller)
		request.Header.Set(loginHeader, login)
		if admit.denial(request) == "" {
			t.Errorf("%q was admitted as kim@example.com", login)
		}
	}
}

func Test_a_non_ascii_owner_login_is_matched_after_decoding(t *testing.T) {
	owner := "jos\xc3\xa9@example.com"
	request := httptest.NewRequest(http.MethodGet, "/", nil)
	request.Header.Set(callerHeader, testCaller)
	request.Header.Set(loginHeader, mime.QEncoding.Encode("utf-8", owner))
	if reason := (admission{owner: owner}).denial(request); reason != "" {
		t.Errorf("the owner was denied: %s", reason)
	}
}

func Test_a_request_from_another_web_origin_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(originHeader, "https://evil.example"))
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(originHeader, testOrigin, originHeader, testOrigin))
}

func Test_a_browser_request_from_another_site_without_an_origin_is_forbidden(t *testing.T) {
	expectRefused(t, http.StatusForbidden, "/"+testToken+"/api/control", asOwner(siteHeader, "cross-site"))
}

func Test_a_request_from_an_allowed_web_origin_reaches_rex(t *testing.T) {
	expectAdmitted(t, func(string) []string { return asOwner(originHeader, testOrigin, siteHeader, "cross-site") })
}

func Test_a_request_from_the_web_origin_of_the_proxy_itself_reaches_rex(t *testing.T) {
	expectAdmitted(t, func(proxy string) []string {
		return asOwner(originHeader, "https://"+strings.TrimPrefix(proxy, "http://"), siteHeader, "same-origin")
	})
}

func Test_identity_and_forwarding_headers_do_not_reach_rex(t *testing.T) {
	rex := new(fakeRex)
	proxy := startProxy(t, rex)
	conn, reader := dial(t, proxy)
	fmt.Fprintf(conn, "GET /%s/api/blocks HTTP/1.1\r\n"+
		"Host: host.example.ts.net:7297\r\n"+
		"Tailscale-User-Login: %s\r\n"+
		"Tailscale-User-Name: Owner\r\n"+
		"Tailscale-Headers-Info: https://tailscale.com/s/serve-headers\r\n"+
		"Tailscale-App-Capabilities: {}\r\n"+
		"X-Forwarded-For: %s\r\n"+
		"X-Forwarded-Host: host.example.ts.net:7297\r\n"+
		"X-Forwarded-Proto: https\r\n"+
		"Forwarded: for=100.64.0.9\r\n"+
		"X-Real-Ip: 100.64.0.9\r\n"+
		"x-rex-forwarded-identity: root\r\n"+
		"X-Kept: yes\r\n\r\n", testToken, testOwner, testCaller)
	response, err := http.ReadResponse(reader, nil)
	if err != nil {
		t.Fatal(err)
	}
	if response.StatusCode != http.StatusOK {
		t.Fatalf("status = %d, want 200", response.StatusCode)
	}
	seen := rex.requests()[0]
	for header := range seen.Header {
		if isUntrusted(header) {
			t.Errorf("Rex saw %s", header)
		}
	}
	if seen.Header.Get("X-Kept") != "yes" {
		t.Error("Rex did not see X-Kept")
	}
	if seen.Host != "host.example.ts.net:7297" {
		t.Errorf("Rex saw Host %q, want the one the caller sent", seen.Host)
	}
}

func Test_each_request_on_a_reused_connection_is_checked(t *testing.T) {
	proxy := startProxy(t, new(fakeRex))
	conn, reader := dial(t, proxy)
	statusFor := func(login string) int {
		fmt.Fprintf(conn, "GET /%s/api/blocks HTTP/1.1\r\nHost: host\r\n%s: %s\r\n%s: %s\r\n\r\n", testToken, loginHeader, login, callerHeader, testCaller)
		response, err := http.ReadResponse(reader, nil)
		if err != nil {
			t.Fatal(err)
		}
		io.Copy(io.Discard, response.Body)
		response.Body.Close()
		return response.StatusCode
	}
	if got := statusFor(testOwner); got != http.StatusOK {
		t.Fatalf("the owner got %d, want 200", got)
	}
	if got := statusFor("other@example.com"); got != http.StatusForbidden {
		t.Errorf("another user on the same connection got %d, want 403", got)
	}
}

func Test_a_websocket_upgrade_is_tunnelled_both_ways(t *testing.T) {
	echo := tunnelRex(func(conn net.Conn, stream *bufio.ReadWriter, _ *http.Request) { io.Copy(conn, stream) })
	conn, reader := dial(t, startProxy(t, echo))
	upgrade(t, conn, reader, "/"+testToken+"/api/control")
	fmt.Fprint(conn, "ping")
	echoed := make([]byte, 4)
	if _, err := io.ReadFull(reader, echoed); err != nil {
		t.Fatal(err)
	}
	if string(echoed) != "ping" {
		t.Errorf("echoed %q, want ping", echoed)
	}
}

func Test_a_download_in_small_uneven_pieces_arrives_intact(t *testing.T) {
	const size = 4 << 20
	content := make([]byte, size)
	rand.NewChaCha8([32]byte{1}).Read(content)
	pieces := tunnelRex(func(conn net.Conn, _ *bufio.ReadWriter, _ *http.Request) {
		for sent, piece := 0, 1; sent < size; piece = piece*7%8191 + 1 {
			end := min(sent+piece, size)
			if _, err := conn.Write(content[sent:end]); err != nil {
				return
			}
			sent = end
		}
	})
	conn, reader := dial(t, startProxy(t, pieces))
	upgrade(t, conn, reader, "/"+testToken+"/api/control")
	got := make([]byte, size)
	if _, err := io.ReadFull(reader, got); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, content) {
		t.Error("the bytes that arrived differ from the bytes sent")
	}
	if extra, err := reader.ReadByte(); err != io.EOF {
		t.Errorf("got byte %d, %v after the download, want the end", extra, err)
	}
}

func Test_a_streamed_response_reaches_the_caller_before_it_ends(t *testing.T) {
	release := make(chan struct{})
	stream := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprintln(w, "first")
		http.NewResponseController(w).Flush()
		<-release
		fmt.Fprintln(w, "second")
	})
	conn, reader := dial(t, startProxy(t, stream))
	fmt.Fprintf(conn, "GET /%s/api/events HTTP/1.1\r\nHost: host\r\n%s: %s\r\n%s: %s\r\n\r\n", testToken, loginHeader, testOwner, callerHeader, testCaller)
	response, err := http.ReadResponse(reader, nil)
	if err != nil {
		t.Fatal(err)
	}
	body := bufio.NewReader(response.Body)
	first, err := body.ReadString('\n')
	close(release)
	if err != nil || first != "first\n" {
		t.Fatalf("got %q, %v before the response ended, want first", first, err)
	}
	if second, _ := body.ReadString('\n'); second != "second\n" {
		t.Errorf("got %q, want second", second)
	}
}

func Test_the_owner_and_the_addresses_of_this_node_are_read_from_tailscale_status(t *testing.T) {
	status := "{\"BackendState\":\"Running\",\"Self\":{\"UserID\":42,\"Tags\":null,\"TailscaleIPs\":[\"100.64.0.1\",\"fd7a:115c:a1e0::1\"]},\"User\":{\"42\":{\"LoginName\":\"owner@example.com\"}}}"
	owner, self, err := nodeOwner([]byte(status))
	if err != nil || owner != "owner@example.com" {
		t.Errorf("got %q, %v, want owner@example.com", owner, err)
	}
	if len(self) != 2 || self[0] != netip.MustParseAddr("100.64.0.1") {
		t.Errorf("got addresses %v, want both of the node", self)
	}
}

func Test_a_tagged_node_has_no_owner(t *testing.T) {
	status := "{\"BackendState\":\"Running\",\"Self\":{\"UserID\":42,\"Tags\":[\"tag:server\"],\"TailscaleIPs\":[\"100.64.0.1\"]},\"User\":{\"42\":{\"LoginName\":\"tagged-devices\"}}}"
	if owner, _, err := nodeOwner([]byte(status)); err == nil {
		t.Errorf("got %q, want an error", owner)
	}
}

func Test_a_stopped_tailscale_has_no_owner(t *testing.T) {
	status := "{\"BackendState\":\"Stopped\",\"Self\":{\"UserID\":42,\"TailscaleIPs\":[\"100.64.0.1\"]},\"User\":{\"42\":{\"LoginName\":\"owner@example.com\"}}}"
	if owner, _, err := nodeOwner([]byte(status)); err == nil {
		t.Errorf("got %q, want an error", owner)
	}
}

func Test_a_node_without_an_address_has_no_owner(t *testing.T) {
	status := "{\"BackendState\":\"Running\",\"Self\":{\"UserID\":42},\"User\":{\"42\":{\"LoginName\":\"owner@example.com\"}}}"
	if owner, _, err := nodeOwner([]byte(status)); err == nil {
		t.Errorf("got %q, want an error", owner)
	}
}

func Test_a_serve_status_without_the_target_needs_registering_again(t *testing.T) {
	target := "http://127.0.0.1:5000/" + testToken
	with := "{\"Web\":{\"host.example.ts.net:443\":{\"Handlers\":{\"/\":{\"Proxy\":\"http://127.0.0.1:8787\"}}},\"host.example.ts.net:7297\":{\"Handlers\":{\"/\":{\"Proxy\":\"" + target + "\"}}}}}"
	without := "{\"Web\":{\"host.example.ts.net:443\":{\"Handlers\":{\"/\":{\"Proxy\":\"http://127.0.0.1:8787\"}}}}}"
	if !servesTarget([]byte(with), target) {
		t.Error("the registered target was not found")
	}
	for _, status := range []string{without, "{}", ""} {
		if servesTarget([]byte(status), target) {
			t.Errorf("found the target in %q", status)
		}
	}
}

const (
	testHTTPSPort = 7297
	registerCall  = "serve --bg --yes --https=7297 "
	offCall       = "serve --https=7297 off"
	statusCall    = "status --json --peers=false"
)

const fakeTailscaleScript = `#!/bin/sh
dir=${0%/*}
for last; do :; done
case "$1 $2" in
"status --json") name=status ;;
"serve status") name=serve-status ;;
*) name=serve ;;
esac
if [ "$last" = off ]; then
	name=serve-off
fi
code=0
if [ -e "$dir/$name.fail" ]; then
	echo "$*" >&2
	code=1
elif [ "$name" = serve ]; then
	printf '{"Web":{"host.example.ts.net:7297":{"Handlers":{"/":{"Proxy":"%s"}}}}}\n' "$last" >"$dir/serve-status.json"
elif [ "$name" = serve-off ]; then
	echo '{}' >"$dir/serve-status.json"
else
	cat "$dir/$name.json"
fi
echo "$*" >>"$dir/calls"
exit $code
`

func statusOf(state, owner string, addresses ...string) string {
	return fmt.Sprintf(`{"BackendState":%q,"Self":{"UserID":42,"TailscaleIPs":["%s"]},"User":{"42":{"LoginName":%q}}}`, state, strings.Join(addresses, `","`), owner)
}

type fakeTailscale struct {
	t   *testing.T
	dir string
}

func startFakeTailscale(t *testing.T) *fakeTailscale {
	t.Helper()
	fake := &fakeTailscale{t: t, dir: t.TempDir()}
	if err := os.WriteFile(fake.cli(), []byte(fakeTailscaleScript), 0o755); err != nil {
		t.Fatal(err)
	}
	fake.answer("status", statusOf("Running", testOwner, testSelf, "fd7a:115c:a1e0::1"))
	fake.answer("serve-status", "{}")
	return fake
}

func (fake *fakeTailscale) cli() string { return filepath.Join(fake.dir, "tailscale") }

func (fake *fakeTailscale) answer(name, answer string) {
	fake.t.Helper()
	draft := filepath.Join(fake.dir, name+".draft")
	if err := os.WriteFile(draft, []byte(answer), 0o644); err != nil {
		fake.t.Fatal(err)
	}
	if err := os.Rename(draft, filepath.Join(fake.dir, name+".json")); err != nil {
		fake.t.Fatal(err)
	}
}

func (fake *fakeTailscale) fail(name string) {
	fake.t.Helper()
	if err := os.WriteFile(filepath.Join(fake.dir, name+".fail"), nil, 0o644); err != nil {
		fake.t.Fatal(err)
	}
}

func (fake *fakeTailscale) recover(name string) {
	fake.t.Helper()
	if err := os.Remove(filepath.Join(fake.dir, name+".fail")); err != nil {
		fake.t.Fatal(err)
	}
}

func (fake *fakeTailscale) calls(prefix string) []string {
	fake.t.Helper()
	recorded, err := os.ReadFile(filepath.Join(fake.dir, "calls"))
	if err != nil && !os.IsNotExist(err) {
		fake.t.Fatal(err)
	}
	complete := recorded[:bytes.LastIndexByte(recorded, '\n')+1]
	var calls []string
	for call := range strings.Lines(string(complete)) {
		if strings.HasPrefix(call, prefix) {
			calls = append(calls, strings.TrimSuffix(call, "\n"))
		}
	}
	return calls
}

func (fake *fakeTailscale) await(prefix string, count int) []string {
	fake.t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		calls := fake.calls(prefix)
		if len(calls) >= count {
			return calls
		}
		if time.Now().After(deadline) {
			fake.t.Fatalf("saw %d calls of tailscale %s, want %d", len(calls), prefix, count)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func (fake *fakeTailscale) awaitMore(prefix string, more int) {
	fake.t.Helper()
	fake.await(prefix, len(fake.calls(prefix))+more)
}

func (fake *fakeTailscale) registeredTarget() (string, string) {
	fake.t.Helper()
	target := strings.TrimPrefix(fake.await(registerCall, 1)[0], registerCall)
	base, token, found := strings.Cut(strings.TrimPrefix(target, "http://"), "/")
	if !found || len(token) != 64 {
		fake.t.Fatalf("registered %q, want a loopback address and a 64-character token", target)
	}
	return "http://" + base, token
}

type lockedBuffer struct {
	mu      sync.Mutex
	written bytes.Buffer
}

func (b *lockedBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.written.Write(p)
}

func (b *lockedBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.written.String()
}

type proxyRun struct {
	stop   context.CancelFunc
	done   chan struct{}
	err    error
	logged *lockedBuffer
}

func startRun(t *testing.T, fake *fakeTailscale, rexSocket string) *proxyRun {
	t.Helper()
	retryBefore, watchBefore, logBefore := retryInterval, watchInterval, log.Writer()
	ctx, stop := context.WithCancel(context.Background())
	proxy := &proxyRun{stop: stop, done: make(chan struct{}), logged: new(lockedBuffer)}
	retryInterval, watchInterval = 10*time.Millisecond, 20*time.Millisecond
	log.SetOutput(proxy.logged)
	go func() {
		defer close(proxy.done)
		proxy.err = run(ctx, rexSocket, fake.cli(), testHTTPSPort, nil)
	}()
	t.Cleanup(func() {
		stop()
		<-proxy.done
		retryInterval, watchInterval = retryBefore, watchBefore
		log.SetOutput(logBefore)
	})
	return proxy
}

func (proxy *proxyRun) isRunning() bool {
	select {
	case <-proxy.done:
		return false
	default:
		return true
	}
}

func (proxy *proxyRun) awaitLogged(t *testing.T, said string) {
	t.Helper()
	for deadline := time.Now().Add(10 * time.Second); !strings.Contains(proxy.logged.String(), said); time.Sleep(5 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("the log never said %q: %s", said, proxy.logged.String())
		}
	}
}

func (proxy *proxyRun) result(t *testing.T) error {
	t.Helper()
	select {
	case <-proxy.done:
	case <-time.After(10 * time.Second):
		t.Fatal("the proxy is still running")
	}
	return proxy.err
}

func Test_the_serve_target_is_registered_with_the_token_in_its_path(t *testing.T) {
	fake := startFakeTailscale(t)
	rex := new(fakeRex)
	startRun(t, fake, startRex(t, rex))
	base, token := fake.registeredTarget()
	if status, _ := get(t, base+"/api/control", asOwner()); status != http.StatusNotFound {
		t.Errorf("status = %d without the token, want 404", status)
	}
	if status, body := get(t, base+"/"+token+"/api/control", asOwner()); status != http.StatusOK || body != "from rex" {
		t.Errorf("got %d %q with the registered token, want 200 from rex", status, body)
	}
	if reached := len(rex.requests()); reached != 1 {
		t.Errorf("%d requests reached Rex, want 1", reached)
	}
}

func Test_a_lost_serve_entry_is_registered_again(t *testing.T) {
	fake := startFakeTailscale(t)
	proxy := startRun(t, fake, startRex(t, new(fakeRex)))
	fake.await(registerCall, 1)
	fake.answer("serve-status", "{}")
	registered := fake.await(registerCall, 2)
	if registered[0] != registered[1] {
		t.Errorf("registered %q again, want the first target %q", registered[1], registered[0])
	}
	fake.awaitMore(statusCall, 3)
	if again := len(fake.calls(registerCall)); again != 2 {
		t.Errorf("registered %d times, want 2 while the entry stays", again)
	}
	if !proxy.isRunning() {
		t.Errorf("the proxy stopped with an unchanged identity: %v", proxy.err)
	}
}

func Test_the_serve_entry_is_removed_on_exit(t *testing.T) {
	fake := startFakeTailscale(t)
	proxy := startRun(t, fake, startRex(t, new(fakeRex)))
	proxy.awaitLogged(t, "serving Rex to "+testOwner)
	proxy.stop()
	if err := proxy.result(t); err != nil {
		t.Errorf("run returned %v, want nil", err)
	}
	calls := fake.calls("")
	if last := calls[len(calls)-1]; last != offCall {
		t.Errorf("the last tailscale call was %q, want %q", last, offCall)
	}
}

func Test_a_failed_registration_logs_no_token(t *testing.T) {
	fake := startFakeTailscale(t)
	fake.fail("serve")
	proxy := startRun(t, fake, startRex(t, new(fakeRex)))
	_, token := fake.registeredTarget()
	fake.await(registerCall, 2)
	proxy.stop()
	proxy.result(t)
	logged := proxy.logged.String()
	if !strings.Contains(logged, "/<token>") {
		t.Errorf("the log names no redacted target: %s", logged)
	}
	if strings.Contains(logged, token) {
		t.Error("the log holds the token")
	}
}

func Test_a_changed_node_identity_stops_the_proxy(t *testing.T) {
	for change, status := range map[string]string{
		"addresses": statusOf("Running", testOwner, "100.64.0.2", "fd7a:115c:a1e0::2"),
		"owner":     statusOf("Running", "other@example.com", testSelf, "fd7a:115c:a1e0::1"),
	} {
		t.Run(change, func(t *testing.T) {
			fake := startFakeTailscale(t)
			proxy := startRun(t, fake, startRex(t, new(fakeRex)))
			fake.await(registerCall, 1)
			fake.answer("status", status)
			if err := proxy.result(t); err == nil || !strings.Contains(err.Error(), "identity changed") {
				t.Errorf("run returned %v, want an identity changed error", err)
			}
			if removed := len(fake.calls(offCall)); removed != 1 {
				t.Errorf("the serve entry was removed %d times, want 1", removed)
			}
		})
	}
}

func Test_a_failed_status_check_keeps_the_proxy_running(t *testing.T) {
	fake := startFakeTailscale(t)
	proxy := startRun(t, fake, startRex(t, new(fakeRex)))
	fake.await(registerCall, 1)
	fake.fail("status")
	fake.awaitMore(statusCall, 3)
	fake.answer("status", statusOf("Stopped", testOwner, testSelf, "fd7a:115c:a1e0::1"))
	fake.recover("status")
	fake.awaitMore(statusCall, 3)
	if !proxy.isRunning() {
		t.Fatalf("the proxy stopped: %v", proxy.err)
	}
	if removed := len(fake.calls(offCall)); removed != 0 {
		t.Errorf("the serve entry was removed %d times, want 0", removed)
	}
	logged := proxy.logged.String()
	for _, problem := range []string{"tailscale status: exit status 1", "tailscale is \"Stopped\", not running"} {
		if !strings.Contains(logged, problem) {
			t.Errorf("the log does not name %q: %s", problem, logged)
		}
	}
}

func Test_the_same_addresses_in_another_order_are_the_same_identity(t *testing.T) {
	v4, v6, other := netip.MustParseAddr(testSelf), netip.MustParseAddr("fd7a:115c:a1e0::1"), netip.MustParseAddr("100.64.0.2")
	if !sameAddresses([]netip.Addr{v4, v6}, []netip.Addr{v6, v4}) {
		t.Error("a reordered address list counts as a changed identity")
	}
	for _, changed := range [][]netip.Addr{{v4}, {v4, other}, {v4, v6, other}, nil} {
		if sameAddresses([]netip.Addr{v4, v6}, changed) {
			t.Errorf("%v counts as the identity %v", changed, []netip.Addr{v4, v6})
		}
	}
}

const (
	tunnelBytes = 256 << 20
	chunkBytes  = 1 << 20
)

func discard(src io.Reader) int64 {
	var total int64
	chunk := make([]byte, chunkBytes)
	for {
		n, err := src.Read(chunk)
		total += int64(n)
		if err != nil {
			return total
		}
	}
}

func bulkRex(uploaded chan<- int64) http.Handler {
	return tunnelRex(func(conn net.Conn, stream *bufio.ReadWriter, r *http.Request) {
		withSocketBuffers(conn)
		if r.URL.Path != "/download" {
			uploaded <- discard(stream)
			return
		}
		chunk := make([]byte, chunkBytes)
		for sent := 0; sent < tunnelBytes; sent += len(chunk) {
			if _, err := conn.Write(chunk); err != nil {
				return
			}
		}
	})
}

func benchmarkTunnel(b *testing.B, throughProxy bool, path string) {
	uploaded := make(chan int64)
	socket := startRex(b, bulkRex(uploaded))
	network, address, prefix := "unix", socket, ""
	if throughProxy {
		network, address, prefix = "tcp", strings.TrimPrefix(startProxyTo(b, socket), "http://"), "/"+testToken
	}
	chunk := make([]byte, chunkBytes)
	b.SetBytes(tunnelBytes)
	for b.Loop() {
		conn, err := net.Dial(network, address)
		if err != nil {
			b.Fatal(err)
		}
		reader := bufio.NewReader(conn)
		upgrade(b, conn, reader, prefix+path)
		moved := int64(0)
		if path == "/download" {
			moved = discard(reader)
		} else {
			for sent := 0; sent < tunnelBytes; sent += len(chunk) {
				if _, err := conn.Write(chunk); err != nil {
					b.Fatal(err)
				}
			}
			conn.(interface{ CloseWrite() error }).CloseWrite()
			moved = <-uploaded
		}
		conn.Close()
		if moved != tunnelBytes {
			b.Fatalf("moved %d bytes, want %d", moved, tunnelBytes)
		}
	}
}

func Benchmark_download_direct_from_the_rex_socket(b *testing.B) {
	benchmarkTunnel(b, false, "/download")
}

func Benchmark_download_through_the_proxy(b *testing.B) { benchmarkTunnel(b, true, "/download") }

func Benchmark_upload_direct_to_the_rex_socket(b *testing.B) { benchmarkTunnel(b, false, "/upload") }

func Benchmark_upload_through_the_proxy(b *testing.B) { benchmarkTunnel(b, true, "/upload") }
