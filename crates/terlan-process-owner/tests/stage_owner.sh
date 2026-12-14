#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd)
stage="$root/compiler/self_host/scripts/self_host_stage_image.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export TERLAN_SELF_HOST_UNIT_CACHE="$work/cache"
export TERLAN_SELF_HOST_CORE_IMAGE_ADAPTER="$work/adapter"
export TERLAN_VM=/bin/true TERLAN_SELF_HOST_HEARTBEAT_SECONDS=1
unset TERLAN_SELF_HOST_PREBUILT_PACKAGE TERLAN_SELF_HOST_SOURCE_IDENTITY
export fixture="$work"
echo X > source
printf '%s\n' "$work/source" > sources
cat > adapter <<'ADAPTER'
#!/usr/bin/env bash
set -eu
printf 'image' > "$5"
if [[ $mode == adapter-error ]]; then exit 11; fi
ADAPTER
cat > compiler <<'COMPILER'
#!/usr/bin/env bash
set -eu
[[ $1 == package-build ]]
echo "$$" > "$fixture/compiler.pid"
package=$5
cache=$6
echo "$TMPDIR" > "$fixture/scratch"
touch "$TMPDIR/unclosed-seal"
mkdir -p "$package/interfaces" "$package/modules" "$cache/interfaces" "$cache/backend"
if [[ $mode == warm ]]; then grep -qx 'success' "$cache/interfaces/test"; fi
echo "$mode" > "$cache/interfaces/test"
printf 'unit\t%s/source\n' "$fixture" > "$package/units.tsv"
echo interface > "$package/interfaces/test.interface"
echo json > "$package/modules/unit.abi1.json"
echo complete > "$package/complete.marker"
case "$mode" in
    success|warm|adapter-error) exit 0 ;;
esac
# Each worker starts a new session. Its child starts another session.
setsid bash -c '
    echo "$$" > "$fixture/worker.pid"
    setsid bash -c '\''
        echo "$$" > "$fixture/grandchild.pid"
        sleep 2
        echo late > "$1/backend/late"
        sleep 4
    '\'' _ "$1" &
    wait
' _ "$cache" &
for ((i=0; i<500; i++)); do
    if [[ -s "$fixture/grandchild.pid" ]]; then break; fi
    sleep .01
done
test -s "$fixture/grandchild.pid"
case "$mode" in
    failed) exit 7 ;;
    abandoned) exit 0 ;;
    *) wait ;;
esac
COMPILER
chmod +x compiler adapter
command=("$stage" "$work/compiler" "$work/sources" "$work/out")
export mode=success
"${command[@]}"
test -x out/bin/terlan-self-host
test ! -e out/.worker-tmp
grep -Fxq "$work/out/package/interfaces/test.interface" out/package/interfaces.manifest
grep -Fxq success cache/interfaces/test
# A clean hit does not start the compiler a second time.
rm compiler.pid
"${command[@]}"
test ! -e compiler.pid
mode=warm
echo Y >> source
"${command[@]}"
grep -Fxq warm cache/interfaces/test
sha256sum out/stage.manifest out/image/terlan-self-host.tvm cache/interfaces/test > previous
echo Z >> source
wait_for_worker() {
    for ((i=0; i<500; i++)); do
        if [[ -s grandchild.pid ]]; then return 0; fi
        sleep .01
    done
    echo 'worker did not start' >&2
    return 1
}
unchanged() {
    for file in compiler.pid worker.pid grandchild.pid; do
        if [[ -s "$file" ]]; then
            pid=$(cat "$file")
            if [[ -e "/proc/$pid" ]] || kill -0 -- "-$pid" 2>/dev/null; then
                echo "stage left PID or process group $pid" >&2
                exit 1
            fi
        fi
    done
    test ! -e cache/backend/late
    test ! -e "$(cat scratch)"
    test ! -e out/.worker-tmp
    sha256sum --quiet -c previous
    if compgen -G '.self-host-*' > /dev/null; then
        echo 'private stage or cache survived cancellation' >&2
        exit 1
    fi
}
for mode in failed abandoned adapter-error timeout launcher-exit parent-exit; do
    rm -f compiler.pid worker.pid grandchild.pid
    result=0
    case "$mode" in
        timeout)
            timeout -k 4s 1s "${command[@]}" || result=$?
            test "$result" = 124
            test -s grandchild.pid ;;
        launcher-exit|parent-exit)
            if [[ $mode == launcher-exit ]]; then
                "${command[@]}" &
                launcher=$!
                wait_for_worker
                kill -KILL "$launcher"
                wait "$launcher" 2>/dev/null || result=$?
                test "$result" = 137
            else
                export -f wait_for_worker
                bash -c '"$@" & wait_for_worker' _ "${command[@]}"
                wait_for_worker
            fi
            for ((i=0; i<300; i++)); do
                if ! compgen -G '.self-host-*' > /dev/null; then break; fi
                sleep .01
            done ;;
        *)
            "${command[@]}" || result=$?
            case "$mode" in
                failed) test "$result" = 7 ;;
                abandoned) test "$result" = 1 ;;
                adapter-error) test "$result" = 11 ;;
            esac ;;
    esac
    unchanged
    printf 'stage owner verified %s\n' "$mode"
done
