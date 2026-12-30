# Invoked by the Rust adapter on a new disposable VM.
set -eu
umask 077
phase=$1 name=$2 digest=$3 source=$4 archive_sha=$5
base="/tmp/$name"
if [ "$(id -u)" = 0 ]; then
    if [ "$phase" = start ]; then
        useradd -m -s /bin/sh rexprobe
        if [ "$source" = copy ]; then chown rexprobe "$base.bin"; fi
    fi
    exec runuser -u rexprobe -- sh -c "$6" rbox "$@"
fi
if [ "$phase" = start ]; then
    mkdir -m 700 "$base"
    cd "$base"
    case "$source" in
        copy) cat "$base.bin" > rex ;;
        pipe) cat > rex ;;
        https://blob.superlogical.com/*)
            curl --proto '=https' --max-time 60 -fsSL "$source" -o rex.zip
            echo "$archive_sha  rex.zip" | sha256sum -c - >/dev/null
            unzip -p rex.zip rex > rex ;;
        *) exit 2 ;;
    esac
    echo "$digest  rex" | sha256sum -c - >/dev/null
    chmod 700 rex
fi
cd "$base"
endpoint="unix://$base/socket"
client() { ./rex -S "$endpoint" --autostart=false "$@"; }
if [ "$phase" = start ]; then
    nohup ./rex server run --listen "$endpoint" --state-dir "$base/state" </dev/null >server.log 2>&1 &
    echo "$!" > pid
    count=0
    while [ ! -S socket ]; do
        count=$((count+1))
        [ "$count" -lt 100 ] || exit 3
        sleep 0.1
    done
    client new "$name" --window Coordinator --json >/dev/null
    client run -s "$name" --wait --shell=none -- /bin/sh -c 'printf %s "$1" > "$2"' task "$name" "$base/result" >/dev/null
fi
test "$(cat result)" = "$name"
client api call server.status
client ls --json
printf '"%s"\n' "$name"
