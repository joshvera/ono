#!/bin/sh
# Takes the place of the script that everybody calls, until the jobs of the older queue have ended. That script is beside this
# one, as older-heavy.sh. Its jobs may still call it. If it marks them with another variable than HEAVY_JOB, change that here.
# Every other call waits until another script is here, and then calls that one with the same process, arguments and streams.
#
# For the last look, this also takes the place of older-heavy.sh, which is closed-heavy.sh then. From that moment, nothing can
# start in the older queue, also not a call that was on its way. Calls from inside its jobs wait until it is opened again.
drain_folder=. drain_older=older-heavy.sh drain_marked=${HEAVY_JOB:+yes}
case $0 in */*) drain_folder=${0%/*} ;; esac
if [ "${0##*/}" = older-heavy.sh ]; then
  drain_older=closed-heavy.sh drain_marked=
fi
if [ -n "$drain_marked" ] || [ "${1-}" = --status ]; then
  exec "$drain_folder/$drain_older" "$@"
fi
echo "heavy.sh: the queue is being replaced. This call waits until that is done, and then goes on by itself" >&2
# As a text of its own, because this file can be replaced at any time. Its first line is what a list of processes shows. It is
# also how a waiter knows this script, so that it does not take another copy of it for the switch.
# The variables have long names, because one that the caller has exported would reach the job with a new value.
exec /bin/sh -c ': heavy-waits-for-the-switch
# The shell would drop an INT that is sent to it alone, and every QUIT.
trap "trap - INT; kill -INT $$" INT
trap "exit 131" QUIT
drain_folder=$1 drain_seen= drain_left=60
shift
while :; do
  sleep 1
  drain_at=$drain_folder/heavy.sh
  drain_now=$(cat "$drain_at" 2> /dev/null)
  case ${HEAVY_JOB:+marked}$drain_now in
    marked*": heavy-waits-for-the-switch"*)
      # Its own queue may be open again.
      drain_at=$drain_folder/older-heavy.sh
      drain_now=$(cat "$drain_at" 2> /dev/null)
      ;;
  esac
  if [ -z "$drain_now" ] || [ ! -x "$drain_at" ]; then
    drain_seen= drain_left=$((drain_left - 1))
    [ "$drain_left" -gt 0 ] && continue
    echo "heavy.sh: for a minute, $drain_at has been missing or not a program. The command was not run" >&2
    exit 86
  fi
  drain_left=60
  case $drain_now in
    *": heavy-waits-for-the-switch"*) ;;
    # Twice the same, so nobody is still writing it.
    "$drain_seen") exec "$drain_at" "$@" ;;
  esac
  drain_seen=$drain_now
done' heavy.sh "$drain_folder" "$@"
