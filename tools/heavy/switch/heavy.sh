#!/bin/sh
# Runs a large command once its memory and cores are free: heavy.sh command [arguments]
# heavy.sh --status [--json] says what runs and what waits.
# A caller can have a short PATH and another HOME, or none. cargo installs into the home of the account.
# The variables have long names, because one that the caller has exported would reach the job with a new value.
eval "heavy_home=~$(id -un)"
heavy_program=
for heavy_at in "$(command -v heavy)" "${HOME-}/.cargo/bin/heavy" "$heavy_home/.cargo/bin/heavy"; do
  if [ -f "$heavy_at" ] && [ -x "$heavy_at" ]; then
    heavy_program=$heavy_at
    break
  fi
done
if [ -z "$heavy_program" ]; then
  echo "heavy.sh: heavy is not installed" >&2
  exit 86
fi
case "${1-}" in --status)
  shift
  exec "$heavy_program" status "$@"
  ;;
esac
exec "$heavy_program" run -- "$@"
