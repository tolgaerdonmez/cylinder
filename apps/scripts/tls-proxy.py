"""Takes TLS on 127.0.0.1 and passes the bytes to a plain port. For ios-simulator.sh.

tls-proxy.py <certificate> <key> <port> <plain port>
"""
import asyncio
import ssl
import sys


async def copy(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    except OSError:
        pass
    finally:
        writer.close()


async def main(certificate, key, port, plain):
    async def serve(reader, writer):
        try:
            hub = await asyncio.open_connection("127.0.0.1", plain)
        except OSError:
            # As Tailscale Serve answers when nothing runs behind it.
            writer.write(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            writer.close()
            return
        await asyncio.gather(copy(reader, hub[1]), copy(hub[0], writer))

    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(certificate, key)
    server = await asyncio.start_server(serve, "127.0.0.1", port, ssl=tls)
    async with server:
        await server.serve_forever()


asyncio.run(main(sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])))
