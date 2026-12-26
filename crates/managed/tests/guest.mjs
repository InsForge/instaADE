import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { createHash, createPublicKey, verify } from 'node:crypto'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { test } from 'node:test'

const script = readFileSync(new URL('../src/prepare.sh', import.meta.url))
const read = file => readFileSync(file, 'utf8')
const hash = data => createHash('sha256').update(data)
const decode = data => JSON.parse(Buffer.from(data, 'base64url'))

test('prepare installs one pinned private service and renews its verified session', async t => {
  const home = mkdtempSync(tmpdir() + '/guest-')
  t.after(() => rmSync(home, { recursive: true, force: true }))
  const base = home + '/.t3-instabox/' + read('/etc/machine-id').trim()
  const file = base + '/session.json'
  const executable = (name, body) => writeFileSync(home + '/' + name, '#!/bin/bash\nset -eu\n' + body, { mode: 0o700 })
  mkdirSync(home + '/package')
  executable('package/t3', `
if [[ $# == 1 && $1 == --version ]]; then echo 't3 v0.1.12'; exit; fi
[[ $# == 10 && $1 == auth && $2 == pairing && $3 == create && $4 == --base-dir && $5 == "$BASE" ]]
[[ $6 == --json && $7 == --ttl && $8 == 5m && $9 == --label ]]
echo '{"credential":"private-bootstrap"}'
`)
  execFileSync('tar', ['czf', home + '/artifact', '-C', home, 'package'])
  const digest = hash(readFileSync(home + '/artifact')).digest('hex')
  executable('curl', `
[[ \${@: -1} == https://github.com/pingdotgg/t3code/releases/download/v0.1.12/t3-0.1.12-linux-x64.tar.gz ]]
while [[ $1 != -o ]]; do shift; done
cp "$HOME/artifact" "$2"
`)
  executable('sudo', `
[[ $1 == -n ]]
shift
if [[ $1 == install && $5 == /etc/systemd/system/instaade-managed.service ]]; then
  cp "$4" "$HOME/unit"
else
  [[ $1 == systemctl ]]
  exec "$@"
fi
`)
  executable('cmp', `
[[ $3 == /etc/systemd/system/instaade-managed.service ]]
exec /usr/bin/cmp "$2" "$HOME/unit"
`)
  executable('systemctl', `
case $1 in
  show)
    case $3 in
      LoadState) [[ $5 == t3-instabox.service ]]; echo "\${DESKTOP:-not-found}" ;;
      ActiveState) if [[ -f $HOME/active ]]; then echo active; else echo inactive; fi ;;
      MainPID) echo "$SERVER_PID" ;;
      *) exit 1 ;;
    esac ;;
  start)
    [[ $2 == instaade-managed.service ]]
    grep -Fx "ExecStart=$HOME/.local/share/instaade-managed/$DIGEST/t3 serve --host 127.0.0.1 --port $PORT --base-dir $BASE /data/workspace" "$HOME/unit"
    [[ -z \${FAILED:-} ]] || exit 1
    mkdir -p "$BASE/userdata"
    printf '{"pid":%s,"host":"127.0.0.1","port":%s,"serverVersion":"0.1.12"}' "$SERVER_PID" "$PORT" > "$BASE/userdata/server-runtime.json"
    echo started >> "$HOME/active" ;;
  is-active) [[ -f $HOME/active ]] ;;
  daemon-reload|enable) exit 0 ;;
  *) exit 1 ;;
esac
`)
  executable('readlink', `
[[ $1 == /proc/$SERVER_PID/exe ]]
echo "$HOME/.local/share/instaade-managed/$DIGEST/t3"
`)
  executable('ss', `
if [[ -n \${PUBLIC:-} ]]; then
  /usr/bin/ss "$@" | sed 's/127.0.0.1/0.0.0.0/'
else
  exec /usr/bin/ss "$@"
fi
`)
  const subjects = []
  const refusals = []
  let publicKey
  const server = createServer(async (req, res) => {
    const send = body => res.end(JSON.stringify(body))
    if (req.url === '/.well-known/t3/environment') return send({ environmentId: 'environment' })
    if (req.url === '/api/auth/session' && !req.headers.authorization) {
      return send({ auth: { sessionMethods: ['dpop-access-token'] }, authenticated: false })
    }
    const [header, payload, signature] = req.headers.dpop.split('.')
    const { jwk } = decode(header)
    publicKey ??= jwk
    assert.deepEqual(jwk, publicKey)
    assert.equal(jwk.d, undefined)
    const key = createPublicKey({ key: jwk, format: 'jwk' })
    assert(verify('sha256', Buffer.from(header + '.' + payload), { key, dsaEncoding: 'ieee-p1363' }, Buffer.from(signature, 'base64url')))
    const proof = decode(payload)
    assert.equal(proof.htm, req.method)
    assert.equal(proof.htu, 'http://127.0.0.1:' + port + req.url)
    if (req.url === '/oauth/token') {
      let body = ''
      for await (const chunk of req) body += chunk
      const form = new URLSearchParams(body)
      subjects.push(form.get('subject_token'))
      assert.equal(form.get('subject_token_type'), form.get('subject_token') === 'private-bootstrap'
        ? 'urn:t3:params:oauth:token-type:environment-bootstrap'
        : 'urn:ietf:params:oauth:token-type:access_token')
      if (subjects.length === 2) {
        res.statusCode = 401
        return send({ error: 'invalid_grant' })
      }
      return send({ token_type: 'DPoP', access_token: 'private-' + subjects.length, expires_in: 3600 })
    }
    assert.equal(req.url, '/api/auth/session')
    const token = 'private-' + subjects.length
    assert.equal(req.headers.authorization, 'DPoP ' + token)
    assert.equal(proof.ath, hash(token).digest('base64url'))
    const refusal = refusals.shift()
    res.statusCode = refusal ?? 200
    send({ authenticated: !refusal })
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  const { port } = server.address()
  const run = async (ok, env = {}, pin = digest, version = '0.1.12') => {
    const shell = spawn('bash', ['-s', '--', version, pin, port], {
      env: { PATH: home + ':' + process.env.PATH, HOME: home, BASE: base,
        SERVER_PID: process.pid, DIGEST: digest, PORT: port, ...env },
      timeout: 5000
    })
    let output = ''
    shell.stdout.on('data', chunk => { output += chunk })
    shell.stderr.on('data', chunk => { output += chunk })
    shell.stdin.end(script)
    const status = await new Promise(resolve => shell.on('close', resolve))
    assert.notEqual(status, null)
    assert.equal(status === 0, ok, JSON.stringify({ env, pin, version, status }))
    assert.equal(output, ok ? 'ready\n' : '')
  }
  await run(false, { DESKTOP: 'loaded' })
  await run(false, {}, '0'.repeat(64))
  await run(false, { FAILED: '1' })
  await run(true)
  assert.equal(statSync(file).mode & 0o777, 0o600)
  await run(true)
  await run(false, {}, digest, '0.1.13')
  await run(false, { PUBLIC: '1' })
  assert.equal(read(home + '/active'), 'started\n')
  assert.deepEqual(subjects, ['private-bootstrap'])
  const expired = { ...JSON.parse(read(file)), expires_at: 0 }
  writeFileSync(file, JSON.stringify(expired))
  await run(true)
  assert.deepEqual(subjects, ['private-bootstrap', 'private-1', 'private-bootstrap'])
  assert.equal(JSON.parse(read(file)).token, 'private-3')
  refusals.push(401)
  await run(true)
  assert.equal(JSON.parse(read(file)).token, 'private-4')
  refusals.push(200, 200)
  await run(false)
  assert.deepEqual(subjects.slice(3), ['private-bootstrap', 'private-bootstrap'])
  assert.equal(JSON.parse(read(file)).token, 'private-4')
  assert.equal(read(home + '/active'), 'started\n')
})
