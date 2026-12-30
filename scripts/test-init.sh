#!/bin/sh
# Real, isolated Rex server and a stand-in for Claude. No cloud or inference.
set -eu
cd "$(dirname "$0")/.."
bin=${1:-"$PWD/target/debug/rbox"}
tmp=$(mktemp -d /tmp/rbox-init.XXXXXXXX)
export RBOX_TEST_REX="$(command -v rex)" RBOX_REX_SOCKET="unix://$tmp/socket"
export HOME="$tmp" PATH="$tmp:$PATH"
unset REX_BLOCK REX_SERVER
printf '#!/bin/sh\nexec "%s" --autostart=false -S "%s" "$@"\n' "$RBOX_TEST_REX" "$RBOX_REX_SOCKET" >"$tmp/rex"
cat > "$tmp/claude" <<'PY'
#!/usr/bin/env python3
import sys, subprocess,json,pathlib,time
spec=json.loads(sys.argv[sys.argv.index('--mcp-config')+1])['mcpServers']['fleet']
p=subprocess.Popen([spec['command'],*spec['args']],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
def request(method, **params):
    print(json.dumps(dict(jsonrpc='2.0',id=1,method=method,params=params)),file=p.stdin,flush=True)
    return json.loads(p.stdout.readline())['result']
def call(name,**arguments):
    r=request('tools/call',name=name,arguments=arguments)
    assert not r['isError'],r
    return json.loads(r['content'][0]['text'])
tools={t['name'] for t in request('tools/list')['tools']}
assert 'propose' in tools and 'scale' not in tools and 'delegate' not in tools
assert call('status')['workers']['tester']['host']=='local'
for i,(file,source) in enumerate([('calc.py','def double(x): return x*2'),('test_calc.py','import unittest,calc\nclass T(unittest.TestCase):\n    def test_it(self): self.assertEqual(calc.double(2),4)')]):
    job=f'job{i}'
    sha=call('propose',id=job,file=file,body=source)['commit']
    assert call('review',id=job,apply=sha)['applied']
check=call('check_python',id='verify',commit=sha,module='calc.py',tests='test_calc.py')['result']
assert check['exit']==0 and 'Ran 1 test' in check['log'],check
pathlib.Path.home().joinpath('passed').touch()
time.sleep(50)
PY
chmod 700 "$tmp/claude" "$tmp/rex"
env -i HOME="$tmp" PATH="$PATH" RBOX_TEST_REX="$RBOX_TEST_REX" RBOX_REX_SOCKET="$RBOX_REX_SOCKET" SHELL=/bin/sh USER="$USER" "$RBOX_TEST_REX" server run --listen "$RBOX_REX_SOCKET" --state-dir "$tmp/state" >"$tmp/server.log" 2>&1 &
pid=$!
cleanup(){ kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -rf "$tmp"; }
trap cleanup EXIT
for i in 1 2 3 4 5; do test -S "$tmp/socket" && break; sleep 1; done
result=$("$bin" init --project demo --provider local --agent claude)
block=$(echo "$result"|jq -er .layout.block)
for i in $(seq 1 30); do
    if test -f "$tmp/passed"; then
        "$bin" init --project demo --provider local --agent claude | jq -e '.created==false'
        echo "Rex chat, proposals, Git review, worker execution and repeat init passed"
        exit 0
    fi
    sleep 1
done
rex capture -b "$block" |sed "/^ *$/d" |tail -24
exit 1
