import asyncio
import json

import websockets


async def handle(ws):
    async for raw in ws:
        msg = json.loads(raw)
        print(msg["command"], msg["payload"])
        reply = {
            "id": msg["id"],
            "type": "response",
            "ok": True,
            "result": {"echo": msg["command"], "payload": msg["payload"]},
            "error": None,
        }
        await ws.send(json.dumps(reply))


async def main():
    # Fake ZenithEditor on the same port as the real one
    async with websockets.serve(handle, "127.0.0.1", 5555):
        await asyncio.Future()


asyncio.run(main())
