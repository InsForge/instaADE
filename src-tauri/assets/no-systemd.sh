if [ ! -d /run/systemd/system ] && [ -f /etc/instabox/identity ]; then
  systemctl() {
    for unit; do :; done
    hook=/usr/local/lib/instabox/data-init.d/$unit
    case $1 in
    enable)
      command sudo tee "$hook" >/dev/null <<'H'
#!/bin/sh
[ ! -d /run/systemd/system ] || exit 0
n=${0##*/} p=/run/$n.pid
up() { grep -qs "$n" "/proc/$(cat "$p" 2>/dev/null || echo 0)/cmdline"; }
get() { sed -n "s/^$1=//p" "/etc/systemd/system/$n.service"; }
case ${1:-start} in
is-active) up; exit ;;
run)
  echo $$ >"$p"
  cd "$(get WorkingDirectory)"
  u=$(get User)
  install -d -m 0700 -o "$u" -g "$u" "/run/user/$u"
  s=0
  while now=$(date +%s); do
    [ $((now - s)) -lt 300 ] || s=$now k=0
    [ $((k += 1)) -le 10 ] || exit 1
    ! setpriv --reuid "$u" --regid "$u" --init-groups env $(get Environment) "$(get ExecStart)" || exit 0
    sleep 3
  done ;;
stop | restart)
  for s in TERM KILL; do
    ! up || pkill "-$s" -s "$(cat "$p")" || :
    for _ in 1 2 3 4 5; do ! up || sleep 1; done
  done ;;
esac
[ "$1" != stop ] && ! up || exit 0
sha256sum </etc/instabox/identity | head -c 32 >/etc/machine-id
setsid -f "$0" run </dev/null >/dev/null 2>&1
H
      command sudo chmod 0755 "$hook" ;;
    start | stop | restart | is-active) [ -x "$hook" ] && command sudo "$hook" "$1" ;;
    esac
  }
  sudo() { if [ "$1" = systemctl ]; then "$@"; else command sudo "$@"; fi; }
fi
