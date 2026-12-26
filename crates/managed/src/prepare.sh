set -euo pipefail
umask 077
{
[[ $# == 3 && $1 =~ ^[0-9][0-9A-Za-z.+-]*$ && $2 =~ ^[a-f0-9]{64}$ ]]
[[ $3 =~ ^[1-9][0-9]{0,4}$ && $3 -le 65535 ]]
[[ $(uname -sm) == 'Linux x86_64' && $HOME =~ ^/[-a-zA-Z0-9_./]+$ ]]
version=$1
digest=$2
port=$3
identity=$(cat /etc/machine-id)
[[ $identity =~ ^[a-f0-9]{32}$ ]]
base="$HOME/.t3-instabox/$identity"
dir="$HOME/.local/share/instaade-managed"
mkdir -p "$dir"
chmod 700 "$dir"
exec 9>"$HOME/.instaade-t3.lock"
flock -n 9
unit=instaade-managed.service
unit_path=/etc/systemd/system/$unit
[[ $(systemctl show -p LoadState --value t3-instabox.service) == not-found ]]
state=$(systemctl show -p ActiveState --value "$unit")
[[ $state == inactive || $state == active || $state == failed ]]
tmp=$(mktemp -d "$dir/stage.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
release="$dir/$digest"
cat > "$tmp/$unit" <<UNIT
[Unit]
Description=InstaADE managed T3
After=network-online.target instabox-data-init.service
RequiresMountsFor=/data
[Service]
User=$(id -u)
Environment=HOME=$HOME XDG_RUNTIME_DIR=/run/user/$(id -u)
WorkingDirectory=/data/workspace
ExecStart=$release/t3 serve --host 127.0.0.1 --port $port --base-dir $base /data/workspace
Restart=on-failure
RestartSec=3
UMask=0077
StandardOutput=null
StandardError=null
[Install]
WantedBy=multi-user.target
UNIT
if [[ $state == active ]]; then
    cmp -s "$tmp/$unit" "$unit_path"
fi
archive="$dir/$digest.tar.gz"
if [[ ! -f $archive ]]; then
    url="https://github.com/pingdotgg/t3code/releases/download/v$version/t3-$version-linux-x64.tar.gz"
    curl -q --proto '=https' -fsSL --retry 2 --max-time 60 -o "$tmp/t3.tar.gz" "$url"
    (cd "$tmp" && printf '%s  t3.tar.gz\n' "$digest" | sha256sum -c -)
    mv "$tmp/t3.tar.gz" "$archive"
else
    printf '%s  %s\n' "$digest" "$archive" | sha256sum -c -
fi
mkdir "$tmp/release"
tar -xzf "$archive" -C "$tmp/release" --strip-components=1 --no-same-owner
if [[ -e $release ]]; then
    diff -qr --no-dereference "$tmp/release" "$release"
else
    [[ $state != active ]]
    mv "$tmp/release" "$release"
fi
actual=$(timeout 10 "$release/t3" --version </dev/null)
[[ $actual == "t3 v$version" || $actual == "$version" || $actual == "v$version" || $actual == "t3 $version" ]]
if [[ $state != active ]]; then
    [[ $(systemctl show -p ActiveState --value "$unit") == "$state" ]]
    sudo -n install -m 0644 "$tmp/$unit" "$unit_path"
    sudo -n systemctl daemon-reload
fi
sudo -n systemctl enable "$unit"
if [[ $state != active ]]; then
    sudo -n systemctl start "$unit"
fi
for ((i=0; i<60; i++)); do
    systemctl is-active --quiet "$unit"
    pid=$(systemctl show -p MainPID --value "$unit")
    sockets=$(ss -H -ltnp "sport = :$port")
    if [[ -n $sockets ]]; then
        [[ $pid =~ ^[1-9][0-9]*$ && $sockets != *$'\n'* ]]
        [[ $sockets == *" 127.0.0.1:$port "* && $sockets == *"pid=$pid,"* ]]
        [[ -s $base/userdata/server-runtime.json ]] && break
    fi
    sleep 1
done
(( i < 60 ))
[[ $(readlink "/proc/$pid/exe") == "$release/t3" ]]
node --input-type=module - "$release/t3" "$base" "$port" "$pid" "$tmp" "$version" <<'NODE'
import { execFileSync } from 'node:child_process'
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomUUID, sign } from 'node:crypto'
import { existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs'

const [cli, base, port, pid, tmp, version] = process.argv.slice(2)
const url = 'http://127.0.0.1:' + port
const read = file => JSON.parse(readFileSync(file, 'utf8'))
const runtime = read(base + '/userdata/server-runtime.json')
if (runtime.pid !== Number(pid) || runtime.serverVersion !== version ||
    runtime.host !== '127.0.0.1' || runtime.port !== Number(port)) process.exit(1)
async function request(path, headers, body, refused = []) {
    const response = await fetch(url + path, {
        method: body ? 'POST' : 'GET', body, headers, redirect: 'error', signal: AbortSignal.timeout(10000)
    })
    if (refused.includes(response.status)) return undefined
    if (!response.ok) process.exit(1)
    return response.json()
}
const { environmentId } = await request('/.well-known/t3/environment')
if (typeof environmentId !== 'string' || !environmentId.trim()) process.exit(1)
const path = '/api/auth/session'
const { auth } = await request(path)
if (!Array.isArray(auth.sessionMethods) || !auth.sessionMethods.includes('dpop-access-token')) process.exit(1)
const file = base + '/session.json'
const session = existsSync(file) ? read(file) : {}
if (session.environmentId && session.environmentId !== environmentId) process.exit(1)
const key = session.key
    ? createPrivateKey({ key: Buffer.from(session.key, 'base64url'), format: 'der', type: 'pkcs8' })
    : generateKeyPairSync('ec', { namedCurve: 'P-256' }).privateKey
const jwk = createPublicKey(key).export({format: 'jwk'})
const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url')
function proof(htm, path, token) {
    const header = encode({ typ: 'dpop+jwt', alg: 'ES256', jwk })
    const ath = token && createHash('sha256').update(token).digest('base64url')
    const payload = encode({ htm, htu: url + path, ath, iat: Math.floor(Date.now()/1000), jti: randomUUID() })
    const data = header + '.' + payload
    const signature = sign('sha256', Buffer.from(data), { key, dsaEncoding: 'ieee-p1363' })
    return data + '.' + signature.toString('base64url')
}
let { token, expires_at } = session
async function authenticated(token) {
    if (typeof token !== 'string' || !token.trim()) process.exit(1)
    const result = await request(path, { authorization: 'DPoP ' + token, dpop: proof('GET', path, token) }, undefined, [401])
    if (result === undefined || result.authenticated === false) return false
    if (result.authenticated !== true) process.exit(1)
    return true
}
if (token && Number.isSafeInteger(expires_at) && expires_at > Date.now() + 600000) {
    if (await authenticated(token)) process.exit(0)
    token = undefined
}

const access = 'urn:ietf:params:oauth:token-type:access_token'
function exchange(subject, type) {
    if (typeof subject !== 'string' || !subject.trim()) process.exit(1)
    return request('/oauth/token', { dpop: proof('POST', '/oauth/token') }, new URLSearchParams({
        grant_type: 'urn:ietf:params:oauth:grant-type:token-exchange',
        subject_token: subject, requested_token_type: access, client_label: 'InstaADE managed',
        subject_token_type: type
    }), type === access ? [400, 401, 403] : [])
}
let result = token && await exchange(token, access)
if (!result) {
    const output = execFileSync(cli, ['auth', 'pairing', 'create', '--base-dir', base, '--json',
        '--ttl', '5m', '--label', 'instaade-managed'], { encoding: 'utf8', timeout: 30000 })
    const subject = JSON.parse(output.slice(output.indexOf('{'))).credential
    result = await exchange(subject, 'urn:t3:params:oauth:token-type:environment-bootstrap')
}
if (result.token_type !== 'DPoP' || !Number.isSafeInteger(result.expires_in) || result.expires_in <= 0) process.exit(1)
token = result.access_token
expires_at = Date.now() + result.expires_in * 1000
if (!await authenticated(token)) process.exit(1)
const stored = { environmentId, mode: 'dpop', token, expires_at,
    key: key.export({ type: 'pkcs8', format: 'der' }).toString('base64url') }
writeFileSync(tmp + '/session', JSON.stringify(stored), { mode: 0o600 })
renameSync(tmp + '/session', file)
NODE
systemctl is-active --quiet "$unit"
[[ $(systemctl show -p MainPID --value "$unit") == "$pid" ]]
} </dev/null >/dev/null 2>&1
echo ready
