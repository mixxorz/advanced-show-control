"""An ordinary independent UDP multicast receiver on the runner."""
import socket, sys
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
udp.bind(('', 13337))
udp.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP,
               socket.inet_aton('225.1.1.1') + socket.inet_aton(sys.argv[1]))
udp.settimeout(30)
print('Peer joined', sys.argv[1], flush=True)
for n in range(6):
    data, addr = udp.recvfrom(65536)
    assert b'replay-01' in data
    print('Peer received announcement', n+1, 'from', addr, flush=True)
