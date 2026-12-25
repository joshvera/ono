#!/bin/sh
# Takes the place of the script that everybody calls, until the jobs of the older queue have ended. That script is beside this
# one, as older-heavy.sh. Its jobs may still call it. If it marks them with another variable than HEAVY_JOB, change that here.
# Every other call waits until another script is here, and then calls that one with the same process, arguments and streams.
case $0 in
  */*) drain_me=$0 ;;
  *) drain_me=./$0 ;;
esac
if [ -n "${HEAVY_JOB-}" ] || [ "${1-}" = --status ]; then
  exec "${drain_me%/*}/older-heavy.sh" "$@"
fi
echo "heavy.sh: the queue is being replaced. This call waits until that is done, and then goes on by itself" >&2
# As a text of its own, because this file can be replaced at any time. Its first line is what a list of processes shows. It is
# also how a waiter knows this script, so that it does not take another copy of it for the switch.
# The variables have long names, because one that the caller has exported would reach the job with a new value.
exec /bin/sh -c ': heavy-waits-for-the-switch
# The shell would drop an INT that is sent to it alone, and every QUIT.
trap "trap - INT; kill -INT $$" INT
trap "exit 131" QUIT
drain_seen= drain_left=60
while :; do
  sleep 1
  drain_now=$(cat "$1" 2> /dev/null)
  if [ -z "$drain_now" ] || [ ! -x "$1" ]; then
    drain_seen= drain_left=$((drain_left - 1))
    [ "$drain_left" -gt 0 ] && continue
    echo "heavy.sh: for a minute, $1 has been missing or not a program. The command was not run" >&2
    exit 86
  fi
  drain_left=60
  case $drain_now in
    *": heavy-waits-for-the-switch"*) ;;
    # Twice the same, so nobody is still writing it.
    "$drain_seen") exec "$@" ;;
  esac
  drain_seen=$drain_now
done' heavy.sh "$drain_me" "$@"
