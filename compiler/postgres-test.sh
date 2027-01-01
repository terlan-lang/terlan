#!/usr/bin/env bash
# The cluster has no network interface. A private Unix socket and database
# exist only for this run. No project URL or inherited database is used.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
fixtures=$root/compiler/programs/inputs/postgres
verifier=${1:-"$fixtures/verify.py"}
[[ $# -le 1 && $verifier == /* && -x $verifier ]] || {
    echo "Usage: $0 [/absolute/path/to/terlan-postgres-verify]" >&2
    exit 2
}
tools=$root/compiler/frontend/_build/native
exec 9<"$root/compiler/frontend/_build/toolchain.lock"
flock -s 9
work=$(mktemp -d /tmp/terlan-pg.XXXXXXXX)
cid=
cleanup() {
    if [[ -n "$cid" ]]; then docker rm -f "$cid" >/dev/null; fi
    rm -r -- "$work"
}
trap cleanup EXIT
cd "$work"
cp "$fixtures/"{Live,Ownership,Lease,Typed}.terl "$fixtures/schema.json" .
digest=49c1a6002f6d479a8dfb95f04bed9d9a8193c50033fe012810e342b65a809603
checking=(--std "$root/std" --sql-verifier "$verifier" --sql-schema schema.json)
if env -i "$tools/Compile" --build "${checking[@]}" rejected.bin Typed.terl >missing 2>&1; then exit 1; fi
grep -Fq '[sql.schema]' missing
checking+=(--sql-schema-sha256 "$digest")
printf '\n' >> schema.json
if env -i "$tools/Compile" --build "${checking[@]}" rejected.bin Typed.terl >changed 2>&1; then exit 1; fi
grep -Fq '[sql.schema] Schema snapshot SHA-256 mismatch' changed
test ! -e rejected.bin
cp "$fixtures/schema.json" .
env -i "$tools/Compile" --build "${checking[@]}" typed.bin Typed.terl
env -i "$tools/RunImage" --emit-host typed.bin typed
cc -std=c11 -O2 -Wall -Wextra -Werror "$root/std/native/libpq/provider.c" \
    $(pkg-config --cflags --libs libpq) -o provider
env -i "$tools/Compile" --build --std "$root/std" main.bin Live.terl
env -i "$tools/RunImage" --emit-host main.bin live
cat > Lost.terl <<'TERLAN'
import std.collections.List.
import std.core.Result.{Err, Ok}.
import std.db.Postgres.
module postgresprobe.Lost.
const Lost = "postgres.indeterminate".
const Unavailable = "postgres.unavailable".
pub main(): Int ->
    case Postgres.connect({url: "postgresql://local"}) {
        Err(issue) where issue.code == Unavailable -> 1;
        Ok(pool) -> case pool.execute("UPDATE fixture SET n=1", []) {
            Err(issue) where issue.code == Lost -> 2;
            _ -> 0
        };
        _ -> 0
    }.
TERLAN
cat > broken <<'SH'
#!/bin/sh
set -eu
echo launched >> attempts
read -r header
body='{"version":1,"status":"ok"}'
printf 'Content-Length: %s\r\n\r\n%s' "${#body}" "$body"
read -r header
exit 1
SH
chmod +x broken
env -i "$tools/Compile" --build --std "$root/std" lost.bin Lost.terl
lost=(env -i TERLAN_POSTGRES_PROVIDER="$work/broken" "$tools/RunImage" lost.bin --allow-environment TERLAN_POSTGRES_PROVIDER)
"${lost[@]}" | grep -Fx 'main = 1'
test ! -e attempts
"${lost[@]}" --allow-process | grep -Fx 'main = 1'
test ! -e attempts
env -i "$tools/RunImage" lost.bin --allow-postgres "$work/broken" | grep -Fx 'main = 2'
test "$(wc -l < attempts)" = 1
for bad in "broken" "$work/broken"; do
    flags=(--allow-postgres "$bad")
    if [[ $bad == /* ]]; then flags+=(--allow-postgres "$bad"); fi
    if env -i "$tools/RunImage" lost.bin "${flags[@]}"; then exit 1; fi
    if env -i "$tools/Compile" --run --std "$root/std" "${flags[@]}" Lost.terl; then exit 1; fi
done
test "$(wc -l < attempts)" = 1
cat > Grant.terl <<'TERLAN'
import std.core.Option.{Some}.
import std.core.Result.
import std.system.{Child, Environment, Process}.
module postgresprobe.Grant.
pub main(): Bool ->
    when {
        Some(path) <- Environment.get("TERLAN_POSTGRES_PROVIDER");
        Some({limit, timeout, input, cwd, env, argv}) <- Child.postgres_request(path);
        Some(other) <- Child.postgres_request("/bin/true")
    } else { _ -> false };
    Process.command("/bin/true").run().is_err()
        and Process.command(path).interactive(65_536).is_err()
        and Child.open_service(other, 65_536, true) == -6
        and Child.open_service({limit, timeout, input, cwd, env, argv + argv}, 65_536, true) == -6
        and Child.open_service({limit, timeout, input, "/", env, argv}, 65_536, true) == -6.
TERLAN
env -i "$tools/Compile" --run --std "$root/std" --allow-postgres "$work/broken" Grant.terl | grep -Fx 'Grant.terl main = true'
test "$(wc -l < attempts)" = 1
mkdir socket
chmod 777 socket
cid=$(docker run --pull never --detach --network none --read-only \
    --tmpfs /var/lib/postgresql:rw,nosuid,nodev,size=128m \
    --tmpfs /var/run/postgresql:rw,nosuid,nodev,size=8m \
    --tmpfs /tmp:rw,nosuid,nodev,size=8m \
    --mount type=bind,src="$work/socket",dst=/pgsock \
    -e POSTGRES_HOST_AUTH_METHOD=trust postgres:18-alpine \
    -c listen_addresses= -c unix_socket_directories=/var/run/postgresql,/pgsock)
for i in {1..40}; do
    if docker exec "$cid" sh -c 'test "$(cat /proc/1/comm)" = postgres && pg_isready -h /pgsock -U postgres'; then break; fi
    if ! test "$(docker inspect -f '{{.State.Running}}' "$cid")" = true; then break; fi
    sleep .5
done
if ! test -S socket/.s.PGSQL.5432; then docker logs "$cid" | tail -20; exit 1; fi
args=(TERLAN_POSTGRES_PROVIDER="$work/provider" TEST_URL="postgresql://postgres@/postgres?host=$work/socket")
grants=(--allow-postgres "$work/provider" --allow-environment TEST_URL)
env -i "${args[1]}" "$tools/RunImage" typed.bin "${grants[@]}" | grep -Fx 'main = true'
env -i "${args[@]}" ./typed | grep -Fx true
env -i "${args[1]}" "$tools/Compile" --run "${checking[@]}" "${grants[@]}" Typed.terl | grep -Fx 'Typed.terl main = true'
env -i "${args[1]}" "$tools/Compile" --session "${checking[@]}" "${grants[@]}" Typed.terl Typed.terl >session 2>&1 || {
    cat session >&2
    exit 1
}
grep 'program_reused=true' session
test "$(grep -Fxc 'Typed.terl main = true' session)" = 2
env -i "${args[1]}" "$tools/RunImage" main.bin --profile "${grants[@]}" | tee result
grep -Fxq 'main = true' result
env -i "${args[@]}" ./live | grep -Fx true
env -i "${args[1]}" "$tools/Compile" --run --std "$root/std" "${grants[@]}" Live.terl | grep -Fx 'Live.terl main = true'
env -i "$tools/Compile" --build --std "$root/std" owner.bin Ownership.terl
env -i "${args[1]}" "$tools/Compile" --run --std "$root/std" "${grants[@]}" Ownership.terl | grep -Fx 'Ownership.terl main = true'
env -i "${args[1]}" "$tools/RunImage" owner.bin "${grants[@]}" | grep -Fx 'main = true'
env -i "$tools/RunImage" --emit-host owner.bin owner
env -i "${args[@]}" ./owner | grep -Fx true
env -i "$tools/Compile" --build --target linux-x86_64-host --std "$root/std" lease Lease.terl
env -i ./lease | grep -Fx true
