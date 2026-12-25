#!/bin/sh
# Runs a large command once its memory and cores are free: heavy.sh command [arguments]
# heavy.sh --status [--json] says what runs and what waits.
case "${1-}" in --status)
  shift
  exec heavy status "$@"
  ;;
esac
exec heavy run -- "$@"
