#!/bin/sh
# Takes the place of the script that everybody calls, until the jobs of the queue in use have ended. The script of that queue is
# beside this one, as older-heavy.sh, and calls from inside its jobs go on to it. If it marks its jobs with another variable than
# HEAVY_JOB, change that here. `--status` goes on to it too, but only alone: with anything after it, an older queue can take it for a
# command. Every other call waits until another script is here, and then calls that one with the same process, arguments and streams.
#
# For the last look, switch.sh also puts this in the place of older-heavy.sh. From then on nothing goes on to that queue, also not a
# call that was on its way, because it could start a job after the look.
drain_folder=. drain_passes=${HEAVY_JOB:+yes}
case $0 in */*) drain_folder=${0%/*} ;; esac
if [ "$#" = 1 ] && [ "$1" = --status ]; then
  drain_passes=yes
fi
if [ -n "$drain_passes" ] && [ "${0##*/}" != older-heavy.sh ]; then
  exec "$drain_folder/older-heavy.sh" "$@"
fi
echo "heavy.sh: the queue is being replaced. This call waits until that is done, and then goes on by itself" >&2
# As a text of its own, because this file can be replaced at any time. Its first line is what a list of processes shows. It is
# also how a waiter knows this script, so that it does not take another copy of it for the switch.
# The variables have long names, because one that the caller has exported would reach the job with a new value.
exec /bin/sh -c ': heavy-waits-for-the-switch
# The shell would drop an INT that is sent to it alone, and every QUIT.
trap "trap - INT; kill -INT $$" INT
trap "exit 131" QUIT
drain_folder=$1 drain_passes=$2 drain_seen= drain_left=60
shift 2
while :; do
  sleep 1
  drain_at=$drain_folder/heavy.sh
  drain_now=$(cat "$drain_at" 2> /dev/null)
  case $drain_passes$drain_now in
    yes*": heavy-waits-for-the-switch"*)
      # The queue in use may take calls again.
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
    # Twice the same, so nobody is still writing it, unless they pause for a second.
    "$drain_seen") exec "$drain_at" "$@" ;;
  esac
  drain_seen=$drain_now
done' heavy.sh "$drain_folder" "$drain_passes" "$@"
