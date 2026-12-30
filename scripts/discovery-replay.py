"""Synthetic zDNS sender and a loopback-only listener for ASC's automatic latency check."""
import socket, struct, time, sys

def field(s):
    raw = s.encode() + b'\0'
    return raw + bytes(-len(raw) % 4)

tcp = socket.socket()
tcp.bind(('127.0.0.1', 0))
tcp.listen()
tcp.settimeout(.15)
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 0)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_LOOP, 1)
start = time.monotonic()
period = float(sys.argv[1]) if len(sys.argv)>1 else .15
deadline = start
print('Synthetic console ready', flush=True)
while time.monotonic() - start < 360:
    if time.monotonic() >= deadline:
        number = int((time.monotonic() - start) / 7)
        message = b''.join(map(field, ['/zDNS', ',ssssi', '_waveslv113._tcp', f'replay-{number}', f'Cloud LV1 {number}', '127.0.0.1']))
        udp.sendto(message + struct.pack('>i', tcp.getsockname()[1]), ('225.1.1.1', 13337))
        deadline += period
    try:
        peer, _ = tcp.accept()
        peer.close()
        print('ASC automatic probe', round(time.monotonic()-start, 2), time.time(), flush=True)
    except TimeoutError:
        pass
