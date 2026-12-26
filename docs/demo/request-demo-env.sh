#!/usr/bin/env bash
# Sets up the token-request demo for docs/demo/request-demo.tape: a token
# signed with a throwaway key, and a stand-in for the service that stores the
# request, is approved three seconds after `kynes collect` starts to wait, and
# publishes the key. Its review URLs are on https://kynes.example.com.
#
# Source from the repository root after `cargo build --bin kynes --example demo_token`:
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

"$KYNES_REQ_DEMO_REPO/target/debug/examples/demo_token" "$KYNES_REQ_DEMO_DIR"

python3 -I - "$KYNES_REQ_DEMO_DIR" <<'PY' &
import json, pathlib, sys, time
from http.server import BaseHTTPRequestHandler, HTTPServer
state = pathlib.Path(sys.argv[1])
class Endpoints(BaseHTTPRequestHandler):
    def do_GET(self):
        operators = json.loads((state / "operators.json").read_text())
        name = self.path.rsplit("/", 1)[-1]
        if self.path.startswith("/api/public/operators/") and name in operators:
            self.answer(200, {"operator": name, "public-key": operators[name]})
        elif self.path == "/api/public/revocations":
            self.answer(200, {"revoked": []})
        else:
            self.answer(404, {"code": "not-found", "message": "No such thing."})
    def do_POST(self):
        sent = json.loads(self.rfile.read(int(self.headers.get("content-length", "0"))))
        if self.path == "/api/agent/requests":
            req_id = sent["pickup-hash"][:32]
            self.answer(201, {
                "id": req_id,
                "status": "pending",
                "created-at": "2026-12-23T08:00:00Z",
                "review-url": f"https://kynes.example.com/requests/{req_id}",
            })
        elif self.path.endswith("/pickup") and sent["wait-seconds"] == 0:
            self.answer(200, {"status": "pending"})
        elif self.path.endswith("/pickup"):
            time.sleep(3)
            self.answer(200, {"status": "approved", "token": (state / "token").read_text().strip()})
        else:
            self.answer(404, {"code": "not-found", "message": "No such thing."})
    def answer(self, code, body):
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
export XDG_STATE_HOME="$KYNES_REQ_DEMO_DIR/state"
# The recording types `$id`, because each request has an id of its own.
PROMPT_COMMAND='id=$(ls "$XDG_STATE_HOME/kynes/requests" 2>/dev/null)'
unset DAG_NAME DAG_RUN_ID KYNES_TOKEN KYNES_SERVICE_URL KYNES_OFFLINE KYNES_PINNED_KEYS
cd "$KYNES_REQ_DEMO_DIR" || return
