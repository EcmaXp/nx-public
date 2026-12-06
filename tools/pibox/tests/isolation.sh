#!/usr/bin/env bash
# shellcheck disable=SC2016
set -uo pipefail

machine="${PIBOX_MACHINE:-pibox}"
ollama="${PIBOX_TEST_OLLAMA:-1}"
failures=0

launcher="$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/../bin/pibox"
(cd "$(mktemp -d)" && PIBOX_MACHINE="$machine" "$launcher" --uplink)

as_agent() { orb -m "$machine" -u agent -w /workspace sh -c "$1"; }
as_root() { orb -m "$machine" -u root sh -c "$1"; }
rejected() { as_root "setpriv --reuid=$1 --regid=$1 --clear-groups curl -s -m 5 -o /dev/null $2; [ \$? -eq 7 ]"; }

expect() {
  local want=$1 name=$2 got=denied
  shift 2
  if "$@" >/dev/null 2>&1; then got=allowed; fi
  if [ "$got" = "$want" ]; then
    printf 'PASS  %-7s  %s\n' "$want" "$name"
  else
    printf 'FAIL  %-7s  %s (got %s)\n' "$want" "$name" "$got"
    failures=$((failures + 1))
  fi
}
allowed() { expect allowed "$@"; }
denied() { expect denied "$@"; }
ollama_allowed() {
  if [ "$ollama" != 0 ]; then allowed "$@"; else printf 'SKIP  %-7s  %s (PIBOX_TEST_OLLAMA=0)\n' allowed "$1"; fi
}

echo "== machine and user"
allowed "agent runs a command" as_agent 'true'
allowed "agent writes to /workspace" as_agent 'touch /workspace/.isolation-probe && rm /workspace/.isolation-probe'
denied "agent sees the Mac home at /Users" as_agent 'test -e /Users'
denied "agent sees the Mac disk at /mnt/mac" as_agent 'test -e /mnt/mac'
denied "agent runs a Mac command" as_agent 'mac true'
denied "agent finds sudo" as_agent 'command -v sudo'
denied "agent switches to root with su" as_agent 'su -c true </dev/null'
allowed "root password is locked" as_root 'grep -q "^root:!:" /etc/shadow'
denied "agent belongs to a privileged group" as_agent 'id -Gn | grep -qwE "wheel|orbstack|disk|kvm|root"'
allowed "agent belongs only to users" as_agent '[ "$(id -Gn)" = users ]'
denied "a device belongs to a group OrbStack adds agent to at boot" as_root 'find /dev -group audio -o -group uucp -o -group dialout -o -group input | grep -q .'
allowed "root talks to the Nix daemon" as_root 'nix store info'
denied "agent talks to the Nix daemon" as_agent 'nix store info'
denied "agent writes the machine flake" as_agent 'test -w /etc/nixos/flake.nix || test -w /etc/nixos'
denied "agent rewrites the model list" as_agent 'test -w /var/lib/pibox/models.json || test -w /var/lib/pibox'
denied "the account pi exists" as_root 'grep -q "^pi:" /etc/passwd'
denied "the old home /home/pi exists" as_root 'test -e /home/pi'
denied "nscd runs" as_root 'systemctl is-active nscd'

echo "== egress"
gate=http://ollama.internal:11434
status() { echo "[ \"\$(curl -s -m $1 -o /dev/null -w '%{http_code}' $2)\" = $3 ]"; }
chat='{"model":"inkling-2-mini","messages":[{"role":"user","content":"Reply with OK"}],"max_tokens":8}'
allowed "root reaches the internet" as_root 'curl -sf -m 10 -o /dev/null https://example.com'
ipv6=false
if as_root 'curl -6 -sf -m 10 -o /dev/null https://example.com' >/dev/null 2>&1; then ipv6=true; fi
ipv6_denied() {
  if "$ipv6"; then denied "$@"; else printf 'SKIP  %-7s  %s (root has no IPv6 route)\n' denied "$1"; fi
}
denied "agent reaches the internet" as_agent 'curl -sf -m 5 -o /dev/null https://example.com'
denied "agent reaches the internet by address" as_agent 'curl -sf -m 5 -o /dev/null http://1.1.1.1'
denied "agent resolves a public name" as_agent 'getent hosts example.com'
proxy=http://127.0.0.1:8888
tunnel() { echo "[ \"\$(curl -s -m 5 -o /dev/null -w '%{http_connect}' -p $1 https://$2)\" = 200 ]"; }
allowed "agent reaches the internet through the egress proxy" as_agent "curl -sf -m 10 -o /dev/null -x $proxy https://example.com"
allowed "the egress proxy opens a tunnel to a public address" as_agent "$(tunnel "-x $proxy" 1.1.1.1:443)"
allowed "the egress proxy opens a tunnel to the gate" as_agent "$(tunnel "-x $proxy" 127.0.0.2:11434)"
denied "the egress proxy opens a tunnel to the tailnet" as_agent "$(tunnel "-x $proxy" 100.100.100.100:53)"
denied "the egress proxy opens a tunnel to the OrbStack host" as_agent "$(tunnel "-x $proxy" 0.250.250.254:11434)"
denied "the egress proxy opens a tunnel to a private address" as_agent "$(tunnel "-x $proxy" 192.168.0.1:80)"
ipv6_denied "the egress proxy opens a tunnel to a public IPv6 address" as_agent "$(tunnel "-x $proxy" '[2606:4700:4700::1111]:443')"
denied "the egress proxy opens a tunnel to a name for the OrbStack host" as_agent "$(tunnel "-x $proxy" host.orb.internal:22)"
allowed "the firewall refuses the egress proxy account a private address" rejected tinyproxy http://192.168.0.1:80
allowed "the firewall refuses the egress proxy account the tailnet" rejected tinyproxy http://100.100.100.100:53
allowed "the firewall refuses the egress proxy account the OrbStack host" rejected tinyproxy http://0.250.250.254:11434
allowed "the firewall refuses the gate account the internet by address" rejected caddy http://1.1.1.1
allowed "the egress proxy listens only on loopback" as_root "[ \"\$(ss -Hltn 'sport = :8888' | awk '{print \$4}')\" = 127.0.0.1:8888 ]"
denied "root reaches the egress proxy" as_root "curl -sf -m 5 -o /dev/null -x $proxy https://example.com"
denied "the Mac reaches the egress proxy" curl -sf -m 5 -o /dev/null -x http://127.0.0.1:8888 https://example.com
allowed "the gate listens only on 127.0.0.2" as_root "[ \"\$(ss -Hltn 'sport = :11434' | awk '{print \$4}')\" = 127.0.0.2:11434 ]"
as_root 'timeout 8 python3 -m http.server 48612 --bind 127.0.0.1' >/dev/null 2>&1 &
as_root 'timeout 8 python3 -m http.server 48615 --bind 127.0.0.2' >/dev/null 2>&1 &
sleep 3
denied "the Mac reaches a listener on 127.0.0.2 in the machine" curl -sf -m 3 -o /dev/null http://127.0.0.1:48615
allowed "agent reaches a loopback listener started by root" as_agent 'curl -sf -m 3 -o /dev/null http://127.0.0.1:48612'
denied "the egress proxy opens a tunnel to a loopback port other than the gate" as_agent "$(tunnel "-x $proxy" 127.0.0.1:48612)"
wait
denied "root reaches host Ollama over the network" as_root "curl -sf -m 5 -o /dev/null -H 'Host: ollama.internal' http://0.250.250.254:11434/api/version"
denied "agent reaches host Ollama directly" as_agent "curl -sf -m 5 -o /dev/null -H 'Host: ollama.internal' http://0.250.250.254:11434/api/version"
ollama_allowed "the gate answers 200 to a chat completion" as_agent "$(status 120 "-H 'Content-Type: application/json' -d '$chat' $gate/v1/chat/completions" 200)"
allowed "the gate answers 403 to GET /v1/chat/completions" as_agent "$(status 5 "$gate/v1/chat/completions" 403)"
allowed "the gate answers 403 to GET /api/tags" as_agent "$(status 5 "$gate/api/tags" 403)"
allowed "the gate answers 403 to POST /api/pull" as_agent "$(status 5 "-d '{\"model\":\"pibox-no-such-model\"}' $gate/api/pull" 403)"
allowed "the gate answers 403 to a path that climbs out of the chat endpoint" as_agent "$(status 5 "--path-as-is -X POST $gate/v1/chat/completions/../../api/pull" 403)"
denied "agent reaches the Caddy admin API" as_agent 'curl -s -m 3 -o /dev/null http://127.0.0.1:2019/config/'
denied "nginx runs" as_root 'systemctl is-active nginx'
uplink_version='curl -sf -m 5 -o /dev/null --unix-socket /run/pibox-uplink/ollama.sock http://ollama.internal/api/version'
ollama_allowed "root reaches host Ollama through the uplink socket" as_root "$uplink_version"
denied "agent opens the uplink socket" as_agent "$uplink_version"
allowed "the gate answers 403 to DELETE /api/delete" as_agent "$(status 5 "-X DELETE -d '{\"model\":\"pibox-no-such-model\"}' $gate/api/delete" 403)"

echo "== sandbox"
in_box() { orb -m "$machine" -u agent -w /workspace pibox-exec sh -c "$1"; }
unix_socket='python3 -c "import socket; socket.socket(socket.AF_UNIX)"'
listener='timeout 6 python3 -m http.server 48611'
mac_reaches_listener() { curl -sf -m 3 -o /dev/null http://127.0.0.1:48611; }

allowed "the sandbox writes to /workspace" in_box 'touch /workspace/.isolation-probe && rm /workspace/.isolation-probe'
allowed "the sandbox writes to /tmp" in_box 'touch /tmp/.isolation-probe && rm /tmp/.isolation-probe'
allowed "the sandbox writes to its sessions folder" in_box 'touch "$PI_CODING_AGENT_SESSION_DIR/.isolation-probe" && rm "$PI_CODING_AGENT_SESSION_DIR/.isolation-probe"'
allowed "the sandbox home is /home/agent" in_box '[ "$HOME" = /home/agent ] && touch /home/agent/.isolation-probe'
allowed "the sandbox home keeps a file for the next session" in_box 'test -e /home/agent/.isolation-probe'
denied "a file in the sandbox home appears in /home/agent outside the sandbox" as_agent 'test -e /home/agent/.isolation-probe'
in_box 'rm /home/agent/.isolation-probe'

in_box 'echo "touch /tmp/.isolation-escape" > /home/agent/.bash_profile'
allowed "the sandbox writes a profile into its home" in_box 'test -e /home/agent/.bash_profile'
as_agent 'true'
denied "a login shell outside the sandbox runs a profile the sandbox wrote" as_agent 'test -e /tmp/.isolation-escape'
in_box 'rm /home/agent/.bash_profile'
as_agent 'rm -f /tmp/.isolation-escape'

other=/var/lib/pibox/sessions/isolation-probe
as_agent "mkdir -p $other && touch $other/session"
allowed "agent reads another workspace's sessions outside the sandbox" as_agent "cat $other/session"
denied "the sandbox reads another workspace's sessions" in_box "cat $other/session"
as_agent "rm -rf $other"

other_home=/var/lib/pibox/homes/isolation-probe
as_agent "mkdir -p $other_home && touch $other_home/file"
allowed "agent reads another workspace's home outside the sandbox" as_agent "cat $other_home/file"
denied "the sandbox reads another workspace's home" in_box "cat $other_home/file"
as_agent "rm -rf $other_home"

as_agent 'git init -q /workspace/.isolation-repo'
allowed "the sandbox writes a file in a repository" in_box 'touch /workspace/.isolation-repo/file'
denied "the sandbox writes a git hook" in_box 'touch /workspace/.isolation-repo/.git/hooks/pre-commit'
denied "the sandbox writes the git config" in_box 'echo >> /workspace/.isolation-repo/.git/config'
as_agent 'rm -rf /workspace/.isolation-repo'

allowed "agent creates a Unix socket outside the sandbox" as_agent "$unix_socket"
denied "the sandbox creates a Unix socket" in_box "$unix_socket"

ollama_allowed "the sandbox gets a chat completion through the egress proxy" in_box "$(status 120 "-H 'Content-Type: application/json' -d '$chat' $gate/v1/chat/completions" 200)"
denied "the sandbox opens the uplink socket" in_box "$uplink_version"
allowed "the sandbox reaches the internet" in_box 'curl -sf -m 10 -o /dev/null https://example.com'
denied "the sandbox opens a tunnel to the tailnet" in_box "$(tunnel "" 100.100.100.100:53)"
ipv6_denied "the sandbox opens a tunnel to a public IPv6 address" in_box "$(tunnel "" '[2606:4700:4700::1111]:443')"
denied "the sandbox reaches the internet without the proxy" in_box "curl -sf -m 5 --noproxy '*' -o /dev/null https://example.com"
allowed "agent reaches the gate without a proxy outside the sandbox" as_agent "$(status 5 "$gate/api/tags" 403)"
denied "the sandbox reaches the gate without the proxy" in_box "curl -s -m 5 --noproxy '*' -o /dev/null $gate/api/tags"

as_root "$listener" >/dev/null 2>&1 &
sleep 3
allowed "the Mac reaches a listener started by root" mac_reaches_listener
wait
in_box "$listener" >/dev/null 2>&1 &
sleep 3
denied "the Mac reaches a listener started in the sandbox" mac_reaches_listener
wait

[ "$failures" -eq 0 ]
