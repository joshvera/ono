#!/bin/sh
# Runs a large command once its memory and cores are free: heavy.sh command [arguments]
# heavy.sh --status [--json] says what runs and what waits.
# A caller can have a short PATH and another HOME, or none. cargo installs into the home of the account.
eval "home=~$(id -un)"
for heavy in "$(command -v heavy)" "${HOME-}/.cargo/bin/heavy" "$home/.cargo/bin/heavy"; do
  [ -x "$heavy" ] && break
done
if [ ! -x "$heavy" ]; then
  echo "heavy.sh: heavy is not installed" >&2
  exit 86
fi
case "${1-}" in --status)
  shift
  exec "$heavy" status "$@"
  ;;
esac
exec "$heavy" run -- "$@"
