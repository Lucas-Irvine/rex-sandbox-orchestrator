#!/bin/sh
set -eu
bin=${0##*/}
fail=$(/bin/cat "$HOME/failure")
case "$bin $*" in
  "curl "*"-o "*) while [ "$1" != -o ]; do shift; done; /bin/cp "$HOME/zip" "$2" ;;
  "curl "*) /bin/cat "$HOME/manifest" ;;
  "freestyle whoami "*) echo '{"credentialSource":"login","team":{"teamId":"demo"}}' ;;
  "freestyle vm list --team demo "*) echo '{"vms":[]}' ;;
  "render workspaces "*) echo '[{"id":"demo"}]' ;;
  "render workspace current "*) if [ "$fail" = workspace ]; then echo '{"id":"other"}'; else echo '{"id":"demo"}'; fi ;;
  "render sandbox-groups list "*) echo '[{"id":"grp"}]' ;;
  "render sandboxes list "*) echo '[]' ;;
  "fly sprites list "*|"sandbox ls "*|"bl "*"get sandbox -o json") echo '[]' ;;
  "vercel whoami") echo demo ;;
  "bl "*"apply -f "*) for file; do :; done; /usr/bin/sed -n 's/.*"name":"\(rbox-[a-z0-9]*\)".*/\1/p' "$file" > "$HOME/name" ;;
  "bl "*"get sandbox rbox-"*) echo '[{"status":"DEPLOYED","spec":{"lifecycle":{"expirationPolicies":[{"type":"ttl-max-age","value":"10m","action":"delete"}]}}}]' ;;
  "fly sprites create "*|"render sandboxes create "*|"sandbox create "*|"freestyle vm create --team demo "*)
    for arg; do case "$arg" in rbox-*) echo "$arg" > "$HOME/name";; esac; done
    n=$(/bin/cat "$HOME/name")
    case "$bin $*" in
      "freestyle "*"--no-internet --ephemeral --no-automatic-restart --idle-timeout-seconds 300")
        if [ "$fail" = unrelated ]; then n=wrong; fi
        echo "{\"slug\":\"$n\",\"id\":\"vm-1\",\"autoDeleteSeconds\":0,\"idleTimeoutSeconds\":300}" ;;
      "render "*"--network-policy deny-all"*) echo "{\"id\":\"sbx-1\",\"name\":\"$n\"}" ;;
      "sandbox "*"--network-policy deny-all"*) : ;;
      "fly "*) : ;;
      *) exit 2 ;;
    esac ;;
  "render sandboxes copy "*|"freestyle vm fs --team demo --output json write vm-1 "*) : ;;
  "freestyle vm exec --team demo "*"vm-1 -- "*|"render sandboxes exec sbx-1 "*|"fly sprites exec "*|"sandbox exec "*|"bl "*"run sandbox "*)
    n=$(/bin/cat "$HOME/name")
    sid=abc
    if [ -f "$HOME/started" ] && [ "$fail" = change ]; then sid=changed; fi
    : > "$HOME/started"
    raw="{\"host_id\":\"h\"}{\"sessions\":[{\"label\":\"$n\",\"session_id\":\"$sid\"}]}\"$n\""
    case "$bin" in
      freestyle|bl) esc=$(printf %s "$raw"|/usr/bin/sed 's/"/\\"/g'); echo "{\"statusCode\":0,\"exitCode\":0,\"stdout\":\"$esc\"}" ;;
      *) echo "$raw" ;;
    esac ;;
  "sandbox stop "*) : ;;
  "freestyle vm delete --team demo --output json vm-1"|"render sandboxes stop sbx-1 --confirm"|"sandbox rm "*|"bl "*"delete sandbox "*|"fly sprites destroy "*"--yes --wait")
    : > "$HOME/deleted"; test "$fail" != cleanup ;;
  *) exit 3 ;;
esac
