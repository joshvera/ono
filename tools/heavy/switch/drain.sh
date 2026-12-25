#!/bin/sh
# Takes the place of the script that everybody calls, until the jobs of the older queue have ended. That script is beside this
# one, as older-heavy.sh. Its jobs may still call it. If it marks them with another variable than HEAVY_JOB, change that here.
older=$(dirname "$0")/older-heavy.sh
if [ -n "${HEAVY_JOB-}" ] || [ "${1-}" = --status ]; then
  exec "$older" "$@"
fi
echo "heavy.sh: the queue is being replaced. Try again in a few minutes" >&2
exit 87
