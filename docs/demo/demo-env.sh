#!/usr/bin/env bash
# Sets up the README's demo for docs/demo/demo.tape: a token signed with a
# throwaway key, and a stand-in for the service's public endpoints that
# publishes the key and an empty revoked list. Source it in an interactive
# bash from the repository root, after `cargo build --bin kynes --example demo_token`:
#
#   source docs/demo/demo-env.sh   # set up, and cd into the demo's directory
#   kynes_demo_down                # tear down (also runs when the shell exits)
#
# Each run owns a fresh temporary directory and a stand-in process that is a
# child of this shell, and teardown touches only those.

kynes_demo_down() {
  if [ -n "${KYNES_DEMO_PID:-}" ] && kill -0 "$KYNES_DEMO_PID" 2>/dev/null; then
    kill "$KYNES_DEMO_PID" 2>/dev/null
    wait "$KYNES_DEMO_PID" 2>/dev/null
  fi
  case "${KYNES_DEMO_DIR:-}" in
    /tmp/kynes-demo.*) [ -f "$KYNES_DEMO_DIR/.kynes-demo" ] && cd / && rm -rf -- "$KYNES_DEMO_DIR" ;;
  esac
  unset KYNES_DEMO_PID KYNES_DEMO_DIR
  trap - EXIT HUP TERM
}

KYNES_DEMO_REPO=$PWD
KYNES_DEMO_DIR=$(mktemp -d /tmp/kynes-demo.XXXXXXXX)
touch "$KYNES_DEMO_DIR/.kynes-demo"
trap kynes_demo_down EXIT HUP TERM

"$KYNES_DEMO_REPO/target/debug/examples/demo_token" "$KYNES_DEMO_DIR"
echo '[]' > "$KYNES_DEMO_DIR/revoked.json"

# The service's two public endpoints, served from the files above.
python3 -I - "$KYNES_DEMO_DIR" <<'PY' &
import json, pathlib, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
state = pathlib.Path(sys.argv[1])
class Endpoints(BaseHTTPRequestHandler):
    def do_GET(self):
        operators = json.loads((state / "operators.json").read_text())
        name = self.path.rsplit("/", 1)[-1]
        if self.path.startswith("/api/public/operators/") and name in operators:
            code, body = 200, {"operator": name, "public-key": operators[name]}
        elif self.path == "/api/public/revocations":
            code, body = 200, {"revoked": json.loads((state / "revoked.json").read_text())}
        else:
            code, body = 404, {"code": "not-found", "message": "No such thing."}
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def log_message(self, *args):
        pass
server = HTTPServer(("127.0.0.1", 0), Endpoints)
(state / "port").write_text(str(server.server_address[1]))
server.serve_forever()
PY
KYNES_DEMO_PID=$!
until [ -s "$KYNES_DEMO_DIR/port" ]; do sleep 0.1; done

printf 'service-url: http://127.0.0.1:%s\n' "$(cat "$KYNES_DEMO_DIR/port")" > "$KYNES_DEMO_DIR/client.yml"
export KYNES_CONFIG="$KYNES_DEMO_DIR/client.yml"
export PATH="$KYNES_DEMO_REPO/target/debug:$PATH"
# The first thread of the demo: kynes detects its identity from this variable.
export T3CODE_THREAD_ID=lead
unset DAG_NAME DAG_RUN_ID KYNES_TOKEN
cd "$KYNES_DEMO_DIR" || return
