#!/usr/bin/env python3
"""Minimal ACP (Agent Client Protocol) JSON-RPC stdio server for KandongKit tests."""
import argparse
import json
import os
import sys
import time


def parse_args():
    p = argparse.ArgumentParser()
    p.add_argument("--mode", default="normal")
    p.add_argument("--log", default=None)
    # Mirrors Cursor's global `--trust` flag; other launch arguments (e.g. `acp`) are ignored.
    p.add_argument("--trust", action="store_true")
    args, _ = p.parse_known_args()
    return args


def tools_option():
    return {
        "id": "tools", "type": "select", "currentValue": "all",
        "options": [{"value": "all"}, {"value": "none"}],
    }


def main():
    args = parse_args()
    mode = args.mode
    authenticated = mode not in ("auth-required", "auth-succeed", "auth-hang")
    session_counter = 0
    sessions = {}
    server_req_id = 1000

    def log_event(event):
        if not args.log:
            return
        with open(args.log, "a", encoding="utf-8") as f:
            f.write(json.dumps(event) + "\n")

    def send(obj):
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

    def read_message():
        line = sys.stdin.readline()
        if not line:
            return None
        return json.loads(line)

    log_event({"event": "started", "pid": os.getpid(), "cwd": os.getcwd(), "mode": mode})

    while True:
        msg = read_message()
        if msg is None:
            break

        method = msg.get("method")
        msg_id = msg.get("id")
        params = msg.get("params") or {}

        if method == "initialize":
            log_event({"method": "initialize", "params": params})
            if mode == "stall-start":
                time.sleep(5)
            image_cap = mode != "no-image"
            send({
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "promptCapabilities": {"image": image_cap, "audio": False},
                        "sessionCapabilities": {"close": {}},
                    },
                    "agentInfo": {"name": "Fake ACP Agent", "version": "1.0"},
                    "authMethods": [{"id": "cursor_login", "name": "Cursor Login"}],
                },
            })
        elif method == "authenticate":
            log_event({"method": "authenticate", "params": params})
            if mode == "auth-hang":
                time.sleep(30)
                continue
            if mode == "auth-succeed" and params.get("methodId") == "cursor_login":
                authenticated = True
                send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
            else:
                send({
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32000, "message": "Authentication failed"},
                })
        elif method == "session/new":
            log_event({"method": "session/new", "params": params})
            if mode == "expired" and session_counter:
                authenticated = False
            if not authenticated:
                send({
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {
                        "code": -32000,
                        "message": "Authentication required",
                        "data": {"message": "Authentication required. Please run login first."},
                    },
                })
                continue
            if mode == "cursor-trust":
                # Mirrors Cursor's ACP workspace trust check: only `--trust` trusts the launch cwd,
                # and the session cwd must be that folder or inside it.
                cwd = os.path.realpath(params.get("cwd") or os.getcwd())
                root = os.path.realpath(os.getcwd())
                if not args.trust or os.path.commonpath([cwd, root]) != root:
                    send({
                        "jsonrpc": "2.0",
                        "id": msg_id,
                        "error": {
                            "code": -32600,
                            "message": "Invalid request",
                            "data": {"message": f"Workspace Trust Required: {cwd} is not trusted. "
                                     "Run 'agent' in this folder interactively to decide, or start the "
                                     "ACP server with --trust, --yolo, or -f if you trust it."},
                        },
                    })
                    continue
            session_counter += 1
            sid = f"sess-{session_counter}"
            sessions[sid] = {"model": "fast-model", "thought_level": "high", "mode": "default"}
            if mode in ("legacy-models", "reject-legacy"):
                result = {
                    "sessionId": sid,
                    "models": {
                        "availableModels": [
                            {"modelId": "legacy-a", "name": "Legacy A"},
                            {"modelId": "legacy-b", "name": "Legacy B"},
                        ],
                        "currentModelId": "legacy-a",
                    },
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            {"id": "default", "name": "Default"},
                            {"id": "ask", "name": "Ask"},
                        ],
                    },
                }
            else:
                result = {
                    "sessionId": sid,
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            {"id": "default", "name": "Default"},
                            {"id": "ask", "name": "Ask"},
                        ],
                    },
                    "configOptions": [
                        {
                            "id": "model",
                            "name": "Model",
                            "category": "model",
                            "type": "select",
                            "currentValue": "fast-model",
                            "options": [
                                {"value": "fast-model", "name": "Fast Model"},
                                {"value": "pro-model", "name": "Pro Model"},
                            ],
                        },
                        {
                            "id": "thought_level",
                            "name": "Thought level",
                            "category": "thought_level",
                            "type": "select",
                            "currentValue": "high",
                            "options": [
                                {"value": "none", "name": "None"},
                                {"value": "low", "name": "Low"},
                                {"value": "medium", "name": "Medium"},
                                {"value": "high", "name": "High"},
                            ],
                        },
                        {
                            "id": "mode",
                            "name": "Mode",
                            "category": "mode",
                            "type": "select",
                            "currentValue": "default",
                            "options": [
                                {"value": "default", "name": "Default"},
                                {"value": "ask", "name": "Ask"},
                            ],
                        },
                    ],
                }
            if mode == "changing":
                result["configOptions"][0]["options"][0]["name"] = f"Model {session_counter}"
            # no-tools-setting never offers the selector; tools-after-ask offers it only once Ask is on.
            if mode not in ("no-tools-setting", "tools-after-ask"):
                result.setdefault("configOptions", []).append(tools_option())
            sessions[sid]["options"] = result.get("configOptions")
            if mode == "close-stdin":
                # Stops reading while staying alive, so the client's next write hits a pipe with no reader.
                os.close(0)
                send({"jsonrpc": "2.0", "id": msg_id, "result": result})
                time.sleep(2)
                break
            send({"jsonrpc": "2.0", "id": msg_id, "result": result})
        elif method == "session/set_config_option":
            log_event({"method": "session/set_config_option", "params": params})
            sid = params.get("sessionId")
            cid = params.get("configId")
            val = params.get("value")
            if cid == "mode" and session_counter > 1:
                if mode == "reject-ask":
                    send({"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32602, "message": "Ask denied"}})
                    continue
                if mode == "stall-ask":
                    time.sleep(5)
            if mode == "ignore-tools" and session_counter > 1 and cid == "tools":
                val = "all"
            session = sessions.get(sid)
            options = session.get("options") if session else None
            if options is None:
                send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
                continue
            session[cid] = val
            for option in options:
                if option.get("id") == cid:
                    option["currentValue"] = val
            if mode == "tools-after-ask" and cid == "mode" and val == "ask" \
                    and not any(o.get("id") == "tools" for o in options):
                options.append(tools_option())
            # Like ACP, reply with the complete, current option list.
            send({"jsonrpc": "2.0", "id": msg_id, "result": {"configOptions": options}})
        elif method == "session/set_model":
            log_event({"method": "session/set_model", "params": params})
            sid = params.get("sessionId")
            if sid in sessions:
                sessions[sid]["model"] = params.get("modelId")
            send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
        elif method == "session/set_mode":
            log_event({"method": "session/set_mode", "params": params})
            if mode == "reject-legacy" and session_counter > 1:
                send({"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32602, "message": "Ask denied"}})
                continue
            sid = params.get("sessionId")
            if sid in sessions:
                sessions[sid]["mode"] = params.get("modeId")
            send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
        elif method == "session/close":
            log_event({"method": "session/close", "params": params})
            send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
        elif method == "session/cancel":
            log_event({"method": "session/cancel", "params": params})
        elif method == "session/prompt":
            log_event({"method": "session/prompt", "params": params})
            sid = params.get("sessionId")
            blocks = params.get("prompt") or []
            has_image = any(b.get("type") == "image" for b in blocks if isinstance(b, dict))

            if mode == "deny-permission":
                server_req_id += 1
                send({
                    "jsonrpc": "2.0",
                    "id": server_req_id,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": sid,
                        "options": [
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
                        ],
                    },
                })
                perm_reply = read_message()
                log_event({"event": "permission_reply", "reply": perm_reply})

            if mode == "tool-call":
                server_req_id += 1
                send({
                    "jsonrpc": "2.0",
                    "id": server_req_id,
                    "method": "fs/read_text_file",
                    "params": {"path": "/etc/passwd"},
                })
                tool_reply = read_message()
                log_event({"event": "tool_reply", "reply": tool_reply})

            if mode == "late" and session_counter == 2:
                time.sleep(0.5)
            if mode == "restart":
                time.sleep(1.4)
            if mode == "slow":
                # Ignore cancellation and keep the original request open beyond its deadline.
                time.sleep(0.05)
                send({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}},
                    },
                })
                for _ in range(100):
                    time.sleep(0.05)
                send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}})
                continue

            if mode == "repeat":
                loop_chunk = "This sentence repeats forever without ending. "
                for _ in range(12):
                    send({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": loop_chunk}},
                        },
                    })
                    time.sleep(0.03)
                time.sleep(4.0)
                send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}})
                continue

            if mode == "refusal":
                send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "refusal"}})
                continue

            if mode == "max-tokens":
                send({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "{\"translation\": \"cut off"}},
                    },
                })
                send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "max_tokens"}})
                continue

            # Normal turn: emit thought chunk, then stream reply chunks.
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "internal thought"}},
                },
            })
            if has_image:
                chunks = ["{\"translation\": ", "\"Image text\", ", "\"readingCorrections\": []}"]
            else:
                chunks = ["{\"translation\": ", "\"Hello world\", ", "\"readingCorrections\": []}"]
            for chunk in chunks:
                send({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": chunk}},
                    },
                })
            send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}})
        else:
            if msg_id is not None:
                send({
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32601, "message": f"Unknown method {method}"},
                })


if __name__ == "__main__":
    main()
