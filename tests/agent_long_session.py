"""Exercise one real isolated agent past both legacy lifetime windows."""
import json
import sys

from agent_contract import Contract, docker


def main(image):
    case = Contract(image, "runc")
    try:
        case.start()
        # A single test-side client removes Docker CLI overhead from each RPC.
        # All commands and the socket are inside this private offline container.
        code = """
import base64
import json
import socket
import time
import uuid


def rpc(message, allowed=False):
    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(10)
        stream.connect('/run/goldenhoop/agent.sock')
        stream.sendall(json.dumps(message).encode()+b'\\n')
        response=json.loads(stream.makefile('rb').readline())
        if allowed:
            assert response['status']=='error' and response['data']['code']=='conflict'
            return
        assert response['status']!='error',response
        return response['data']['value']


def wait(run,state):
    limit=time.monotonic()+10
    while time.monotonic()<limit:
        result=rpc(dict(method='inspect',id=run))
        if result['state']==state:return result
        assert result['state'] in ('pending','running'),result
        time.sleep(.01)
    raise RuntimeError('command timeout')


first=None
for i in range(260):
    run=str(uuid.uuid4())
    command=dict(method='start',id=run,command=dict(argv=['/bin/sh','-c','echo x >>sentinel'],timeout_seconds=10))
    if first is None:first=command
    rpc(command)
    result=wait(run,'succeeded')
    assert result['exit_code']==0 and result['cleanup']=='complete'
    ev=rpc(dict(method='events',id=run,after=0))
    assert sum(e['kind']=='completed' for e in ev)==1
    rpc(dict(method='events',id=run,after=ev[-1]['sequence']))
assert rpc(first)['state']=='succeeded'
assert len(open('/workspace/sentinel','rb').readlines())==260
rpc(dict(first,command=dict(argv=['/bin/false'],timeout_seconds=10)),True)
run=str(uuid.uuid4())
rpc(dict(method='start_session',id=run,session=dict(command=dict(argv=['/bin/sh','-c','cat >stream'],timeout_seconds=180))))
wait(run,'running')
def control(seq,payload):
    return dict(method='session_control',id=run,control=dict(sequence=seq,action=dict(kind='write',data_base64=base64.b64encode(payload).decode())))
payload=b'y'*1024
for i in range(1,1101):
    message=control(i,payload)
    receipt=rpc(message)
    assert receipt['state']=='applied' and receipt['sequence']==i
    if i%100==0: assert rpc(message)==receipt
rpc(control(1,payload),True)
rpc(control(1100,b'z'),True)
rpc(dict(method='session_control',id=run,control=dict(sequence=1101,action=dict(kind='close_input'))))
assert wait(run,'succeeded')['cleanup']=='complete'
assert open('/workspace/stream','rb').read()==payload*1100
print(json.dumps(dict(commands=260,inputs=1100,bytes_sent=1100*1024,exact_once=True)))
"""
        result = docker("exec", "-i", "--user", "0", case.container,
                        "python3", "-B", "-", input_text=code, timeout=360)
        assert json.loads(result)["exact_once"]
        print(result)
    finally:
        case.cleanup()
    print("verified agent test cleanup")


if __name__ == "__main__":
    main(sys.argv[1])
