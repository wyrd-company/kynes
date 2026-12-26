#!/usr/bin/env bash
# Sets up the token-request demo for docs/demo/request-demo.tape: a stand-in
# for POST /api/agent/requests that records synthetic proposals and
# returns a deterministic review URL on https://kynes.example.com.
#
# Source from the repository root after `cargo build --bin kynes`:
#
#   source docs/demo/request-demo-env.sh
#   kynes_request_demo_down

kynes_request_demo_down() {
  if [ -n "${KYNES_REQ_DEMO_PID:-}" ] && kill -0 "$KYNES_REQ_DEMO_PID" 2>/dev/null; then
    kill "$KYNES_REQ_DEMO_PID" 2>/dev/null
    wait "$KYNES_REQ_DEMO_PID" 2>/dev/null
  fi
  case "${KYNES_REQ_DEMO_DIR:-}" in
    /tmp/kynes-req-demo.*) [ -f "$KYNES_REQ_DEMO_DIR/.kynes-demo" ] && cd / && rm -rf -- "$KYNES_REQ_DEMO_DIR" ;;
  esac
  unset KYNES_REQ_DEMO_PID KYNES_REQ_DEMO_DIR
  trap - EXIT HUP TERM
}

KYNES_REQ_DEMO_REPO=$PWD
KYNES_REQ_DEMO_DIR=$(mktemp -d /tmp/kynes-req-demo.XXXXXXXX)
touch "$KYNES_REQ_DEMO_DIR/.kynes-demo"
trap kynes_request_demo_down EXIT HUP TERM

python3 -I - "$KYNES_REQ_DEMO_DIR" <<'PY' &
import json, pathlib, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
state = pathlib.Path(sys.argv[1])
ids = ["0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210"]
count = [0]
class Endpoints(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        _ = self.rfile.read(length)
        if self.path == "/api/agent/requests":
            req_id = ids[count[0] % len(ids)]
            count[0] += 1
            code, body = 201, {
                "id": req_id,
                "status": "pending",
                "created-at": "2026-12-23T08:00:00Z",
                "review-url": f"https://kynes.example.com/requests/{req_id}",
            }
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
KYNES_REQ_DEMO_PID=$!
until [ -s "$KYNES_REQ_DEMO_DIR/port" ]; do sleep 0.1; done

printf 'service-url: http://127.0.0.1:%s\n' "$(cat "$KYNES_REQ_DEMO_DIR/port")" > "$KYNES_REQ_DEMO_DIR/client.yml"
printf 'http://127.0.0.1:%s: { name: demo, secret: { value: a-synthetic-secret-for-the-recording } }\n' "$(cat "$KYNES_REQ_DEMO_DIR/port")" > "$KYNES_REQ_DEMO_DIR/credentials.yml"
export KYNES_CONFIG="$KYNES_REQ_DEMO_DIR/client.yml"
export KYNES_CREDENTIALS="$KYNES_REQ_DEMO_DIR/credentials.yml"
export PATH="$KYNES_REQ_DEMO_REPO/target/debug:$PATH"
export T3CODE_THREAD_ID=lead
unset DAG_NAME DAG_RUN_ID KYNES_TOKEN KYNES_SERVICE_URL KYNES_OFFLINE KYNES_PINNED_KEYS
cd "$KYNES_REQ_DEMO_DIR" || return
