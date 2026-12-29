#!/usr/bin/env python3
"""Native wake acceptance probe using an isolated Codex server and FAMP broker.

Install websocket-client in a Python virtualenv, build FAMP, then run
python scripts/test-codex-native-wake.py target/debug/famp.
Requires Codex CLI on PATH. The model fixture binds loopback; no login is used.
"""

import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from websocket import create_connection


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        time.sleep(2)
        item = {
            "type": "message",
            "id": "msg_1",
            "role": "assistant",
            "status": "completed",
            "content": [
                {"type": "output_text", "text": "Probe complete.", "annotations": []}
            ],
        }
        response = {
            "id": "resp_1",
            "object": "response",
            "created_at": 0,
            "status": "completed",
            "model": "gpt-5",
            "output": [item],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2},
        }
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in [
            {
                "type": "response.created",
                "response": dict(response, status="in_progress", output=[]),
            },
            {"type": "response.output_item.added", "output_index": 0, "item": item},
            {"type": "response.output_item.done", "output_index": 0, "item": item},
            {"type": "response.completed", "response": response},
        ]:
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path, help="Path to a built FAMP binary")
args = parser.parse_args()
binary = str(args.binary.resolve(strict=True))

with (
    tempfile.TemporaryDirectory(prefix="fw.", dir="/tmp") as d,
    ThreadingHTTPServer(("127.0.0.1", 0), Model) as model,
):
    threading.Thread(target=model.serve_forever, daemon=True).start()
    env = dict(
        os.environ,
        CODEX_HOME=d,
        FAMP_BUS_SOCKET=d + "/bus.sock",
        FAMP_HOME=d + "/famp-home",
    )
    os.mkdir(d + "/app-server-control")
    endpoint = d + "/app-server-control/app-server-control.sock"
    env["XDG_STATE_HOME"] = d + "/state"
    env["FAMP_LOCAL_ROOT"] = d + "/local"
    config = f'model = "gpt-5"\nmodel_provider = "probe"\n[model_providers.probe]\nname = "Synthetic approval fixture"\nbase_url = "http://127.0.0.1:{model.server_port}/v1"\nwire_api = "responses"\n'
    config += (
        "[mcp_servers.famp]\ncommand = " + json.dumps(binary) + '\nargs = ["mcp"]\n'
    )
    config += (
        "[mcp_servers.famp.env]\nFAMP_BUS_SOCKET = "
        + json.dumps(env["FAMP_BUS_SOCKET"])
        + "\nCODEX_HOME = "
        + json.dumps(d)
        + "\nXDG_STATE_HOME = "
        + json.dumps(d + "/state")
        + "\n"
    )
    with open(d + "/config.toml", "w") as f:
        f.write(config)
    with open(d + "/server.log", "w+") as log:
        broker = subprocess.Popen(
            [binary, "broker", "--socket", env["FAMP_BUS_SOCKET"], "--no-idle-exit"],
            cwd=d,
            env=env,
            stdout=log,
            stderr=log,
        )
        server = subprocess.Popen(
            ["codex", "app-server", "--listen", "unix://" + endpoint],
            cwd=d,
            env=env,
            stdout=log,
            stderr=log,
        )
        try:
            for _ in range(60):
                if os.path.exists(endpoint) or server.poll() is not None:
                    break
                time.sleep(0.1)
            if not os.path.exists(endpoint):
                log.seek(0)
                raise SystemExit(log.read())

            def connect():
                sock = socket.socket(socket.AF_UNIX)
                sock.connect(endpoint)
                ws = create_connection("ws://localhost/", socket=sock, timeout=12)

                def send(v):
                    ws.send(json.dumps(v))

                def recv():
                    return json.loads(ws.recv())

                def call(method, params):
                    n = time.monotonic_ns()
                    send(dict(id=n, method=method, params=params))
                    while True:
                        msg = recv()
                        if msg.get("id") == n and "method" not in msg:
                            return msg.get("result", msg.get("error"))

                call(
                    "initialize",
                    {
                        "clientInfo": {"name": "famp-approval", "version": "1"},
                        "capabilities": {"experimentalApi": True},
                    },
                )
                send({"method": "initialized"})
                return ws, call

            ws, call = connect()

            def start():
                return call(
                    "thread/start",
                    {
                        "cwd": d,
                        "threadSource": "user",
                        "sandbox": "read-only",
                        "approvalPolicy": "never",
                    },
                )["thread"]["id"]

            def tool(thread, name, arguments):
                return call(
                    "mcpServer/tool/call",
                    {
                        "threadId": thread,
                        "server": "famp",
                        "tool": name,
                        "arguments": arguments,
                    },
                )

            receiver, sender = start(), start()
            for thread, name, listen in (
                (receiver, "wake-probe", True),
                (sender, "wake-sender", False),
            ):
                print(
                    "thread",
                    name,
                    call("thread/read", {"threadId": thread})["thread"]["threadSource"],
                    flush=True,
                )
                result = tool(
                    thread, "famp_register", {"identity": name, "listen": listen}
                )
                print("register", name, result, flush=True)
                if listen:
                    body = json.loads(result["content"][0]["text"])
                    assert body.get("wake_readiness") == "native", body
            transcript = d + "/rollout.jsonl"
            with open(transcript, "w") as fixture:
                fixture.write(
                    json.dumps(
                        {
                            "type": "event_msg",
                            "payload": {
                                "type": "mcp_tool_call_end",
                                "call_id": "c1",
                                "invocation": {
                                    "server": "famp",
                                    "tool": "famp_register",
                                    "arguments": {
                                        "identity": "wake-probe",
                                        "listen": True,
                                    },
                                },
                                "result": {"Ok": {"content": [], "isError": False}},
                            },
                        }
                    )
                    + "\n"
                )
            hook_input = json.dumps(
                {"transcript_path": transcript, "hook_event_name": "Stop"}
            )
            hook = [binary, "hook", "codex-stop", "--timeout", "5s"]
            outcome = subprocess.run(
                hook,
                input=hook_input,
                env=env,
                text=True,
                capture_output=True,
                timeout=2,
            )
            assert outcome.returncode == 0 and not outcome.stdout, outcome
            print(
                "PASS: Stop hook returned promptly while native wake held the lock",
                flush=True,
            )
            print(
                "send",
                tool(
                    sender,
                    "famp_send",
                    {
                        "mode": "open",
                        "peer": "wake-probe",
                        "title": "Fixture",
                        "body": "This content stays in the inbox.",
                    },
                ),
                flush=True,
            )
            for _ in range(24):
                result = call(
                    "thread/read", {"threadId": receiver, "includeTurns": True}
                )
                if "FAMP inbox notification." in json.dumps(result):
                    assert "This content stays in the inbox." not in json.dumps(result)
                    print("PASS: idle thread received fixed notice", flush=True)
                    break
                time.sleep(0.25)
            else:
                raise AssertionError("idle notification did not arrive")

            def read_turns(t):
                return call("thread/read", {"threadId": t, "includeTurns": True})[
                    "thread"
                ]["turns"]

            def until(predicate, message):
                for _ in range(40):
                    if predicate():
                        return
                    time.sleep(0.2)
                raise AssertionError(message)

            until(
                lambda: read_turns(receiver)[-1]["status"] == "completed",
                "idle wake not completed",
            )
            print("inbox", tool(receiver, "famp_inbox", {}), flush=True)
            call(
                "turn/start",
                {
                    "threadId": receiver,
                    "input": [
                        {
                            "type": "text",
                            "text": "Keep the fixture busy.",
                            "text_elements": [],
                        }
                    ],
                },
            )
            tool(
                sender,
                "famp_send",
                {
                    "mode": "open",
                    "peer": "wake-probe",
                    "title": "Active fixture",
                    "body": "Peer active content.",
                },
            )
            until(
                lambda: (
                    "FAMP inbox notification." in json.dumps(read_turns(receiver)[-1])
                ),
                "active steer did not arrive",
            )
            assert len(read_turns(receiver)) == 2
            print(
                "PASS: active notification was steered into the existing turn",
                flush=True,
            )
            until(
                lambda: read_turns(receiver)[-1]["status"] == "completed",
                "active wake not completed",
            )
            tool(receiver, "famp_inbox", {})
            print(
                "listen off",
                tool(receiver, "famp_set_listen", {"listen": False}),
                flush=True,
            )
            tool(
                sender,
                "famp_send",
                {
                    "mode": "open",
                    "peer": "wake-probe",
                    "title": "Opt-out fixture",
                    "body": "Opt-out content.",
                },
            )
            time.sleep(2)
            assert len(read_turns(receiver)) == 2
            print("PASS: listen:false prevented a new turn", flush=True)
            print(
                "listen on",
                tool(receiver, "famp_set_listen", {"listen": True}),
                flush=True,
            )
            tool(
                sender,
                "famp_send",
                {
                    "mode": "open",
                    "peer": "wake-probe",
                    "title": "Opt-in fixture",
                    "body": "Opt-in content.",
                },
            )
            until(
                lambda: len(read_turns(receiver)) == 3,
                "wake did not resume after listen re-enabled",
            )
            print("PASS: listen:true re-armed wake", flush=True)
            assert (
                "native"
                in subprocess.run(
                    [binary, "inspect", "wake", "--identity", "wake-probe", "--json"],
                    cwd=d,
                    env=env,
                    capture_output=True,
                    text=True,
                ).stdout
            )
            print("PASS: inspect wake reports native mode", flush=True)

            def finished():
                return read_turns(receiver)[-1]["status"] == "completed"

            until(finished, "third turn did not complete")
            tool(receiver, "famp_inbox", {})
            second = start()
            second_result = tool(
                second, "famp_register", {"identity": "wake-other", "listen": True}
            )
            assert '"wake_readiness":"native"' in second_result["content"][0]["text"]
            tool(
                sender,
                "famp_send",
                {
                    "mode": "open",
                    "peer": "wake-other",
                    "title": "Other fixture",
                    "body": "Other content.",
                },
            )
            until(lambda: len(read_turns(second)) == 1, "second identity did not wake")
            assert len(read_turns(receiver)) == 3
            print(
                "PASS: separate identities routed to their own Codex threads",
                flush=True,
            )
            os.rename(endpoint, endpoint + ".hidden")
            try:
                fallback = start()
                result = tool(
                    fallback,
                    "famp_register",
                    {"identity": "wake-fallback", "listen": True},
                )
                body = json.loads(result["content"][0]["text"])
                assert (
                    body["active"] == "wake-fallback"
                    and body["wake_readiness"] == "unknown"
                )
                tool(
                    sender,
                    "famp_send",
                    {
                        "mode": "open",
                        "peer": "wake-probe",
                        "title": "Unavailable socket",
                        "body": "Mailbox fixture",
                    },
                )
                time.sleep(0.6)
                assert len(read_turns(receiver)) == 3
            finally:
                os.rename(endpoint + ".hidden", endpoint)
            until(
                lambda: len(read_turns(receiver)) == 4,
                "pending notice did not survive socket outage",
            )
            assert "Mailbox fixture" in str(tool(receiver, "famp_inbox", {"since": 0}))
            print(
                "PASS: temporary socket outage preserved and retried the pending notice",
                flush=True,
            )
            until(finished, "fourth turn did not complete")

            reader, reader_call = connect()
            try:
                send_finished = threading.Event()

                def send_to_waiter():
                    time.sleep(0.5)
                    reader_call(
                        "mcpServer/tool/call",
                        {
                            "threadId": sender,
                            "server": "famp",
                            "tool": "famp_send",
                            "arguments": {
                                "mode": "open",
                                "peer": "wake-probe",
                                "title": "Explicit await",
                                "body": "Await fixture",
                            },
                        },
                    )
                    send_finished.set()

                delivery = threading.Thread(target=send_to_waiter)
                delivery.start()
                awaited = tool(receiver, "famp_await", {"timeout_seconds": 4})
                delivery.join()
                assert send_finished.is_set() and "Await fixture" in str(awaited), (
                    awaited
                )
                assert len(read_turns(receiver)) == 4
                print(
                    "PASS: explicit FAMP await received the message without a native notice",
                    flush=True,
                )
            finally:
                reader.close()
            membership = tool(receiver, "famp_join", {"channel": "wake-fixture"})
            assert not membership.get("isError"), membership
            before_restart = tool(receiver, "famp_whoami", {})
            assert json.loads(before_restart["content"][0]["text"])["joined"], (
                before_restart
            )
            broker.terminate()
            broker.wait(timeout=5)
            broker = subprocess.Popen(
                [
                    binary,
                    "broker",
                    "--socket",
                    env["FAMP_BUS_SOCKET"],
                    "--no-idle-exit",
                ],
                cwd=d,
                env=env,
                stdout=log,
                stderr=log,
            )
            until(
                lambda: Path(env["FAMP_BUS_SOCKET"]).exists(),
                "private broker failed to restart",
            )

            def receiver_registered():
                sessions = subprocess.run(
                    [binary, "sessions"],
                    cwd=d,
                    env=env,
                    text=True,
                    capture_output=True,
                    timeout=4,
                )
                return '"name":"wake-probe"' in sessions.stdout

            until(receiver_registered, "native worker did not restore its registration")
            after_restart = tool(receiver, "famp_whoami", {})
            recovered = json.loads(after_restart["content"][0]["text"])
            assert recovered["active"] == "wake-probe" and recovered["joined"] == [], (
                recovered
            )
            print("PASS: restored registration has no channel memberships", flush=True)
            new_sender = start()
            tool(
                new_sender,
                "famp_register",
                {"identity": "restart-sender", "listen": False},
            )
            tool(
                new_sender,
                "famp_send",
                {
                    "mode": "open",
                    "peer": "wake-probe",
                    "title": "Restart fixture",
                    "body": "Mail from the restarted broker.",
                },
            )
            until(
                lambda: len(read_turns(receiver)) > 4,
                "the thread did not wake after broker restart",
            )
            assert "Mail from the restarted broker." in str(
                tool(receiver, "famp_inbox", {})
            )
            print(
                "PASS: native wake recovered after the private broker restarted",
                flush=True,
            )
            ws.close()
        finally:
            broker.terminate()
            broker.wait(timeout=5)
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
