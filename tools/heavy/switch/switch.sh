#!/bin/sh
# Puts heavy in the place of an older queue, or the older one back. The two never run jobs at the same time.
#   switch.sh drain FOLDER     new calls wait from now on. FOLDER has the heavy.sh that everybody calls
#   switch.sh finish FOLDER    switches, if nothing of the queue in use is left. Otherwise nothing changes, and it ends with 3
#   switch.sh give-up FOLDER   puts the script of the queue in use back, and the calls that wait go on there
# At the first doubt it stops, and says why. Whenever it was stopped or killed, it can be called again, with any of the three.
#
# Beside heavy.sh, FOLDER then has:
#   older-heavy.sh    where calls from inside a job go: the script of the queue in use, or the drain once that takes no more calls
#   closed-heavy.sh   the script of the queue in use, while it takes no more calls
#   before-heavy.sh   the older script, to go back to
#
# The older queue is expected to be a heavy.sh that runs a heavy.py beside it. `heavy.sh --status` has to tell of an empty queue in
# one line that begins with "reserved: 0 ". For another one, change `whose` and the two looks for that here.
set -eu

stop() {
  echo "switch.sh: $*" >&2
  exit 2
}

whose() {
  if [ ! -f "$1" ] || [ ! -s "$1" ] || [ ! -x "$1" ]; then
    echo nobody
  elif grep -q ': heavy-waits-for-the-switch' "$1"; then
    echo drain
  elif grep -q '^exec "$heavy_program" run -- ' "$1"; then
    echo heavy
  elif grep -q 'heavy\.py' "$1"; then
    echo older
  else
    echo unknown
  fi
}

# At once, because a shell reads a script as it goes. A link stays the same file, so `finish` can ask who has it open.
link() {
  # Some mv refuse to put a file in its own place.
  if [ "$1" -ef "$2" ]; then return; fi
  rm -f new-heavy.sh
  ln "$1" new-heavy.sh
  mv -f new-heavy.sh "$2"
}

copy() {
  rm -f new-heavy.sh
  install -m 755 "$scripts/$1" new-heavy.sh
  mv -f new-heavy.sh "$2"
}

# Whether calls can go on in the other queue, so that nobody waits in vain.
check_the_other() {
  case $1 in
    older) "$scripts/heavy.sh" --status > /dev/null || stop "heavy does not work yet" ;;
    heavy) [ "$(whose before-heavy.sh)" = older ] || stop "before-heavy.sh is not the script of the older queue" ;;
    *) stop "it is not clear which queue is in use" ;;
  esac
}

left() {
  echo "switch.sh: not yet. $1" >&2
  for pid in $2; do
    [ "$pid" != "$$" ] || continue
    ps -ww -o pid= -o command= -p "$pid" | cut -c 1-200 >&2
  done
  exit 3
}

is_closed=
end() {
  trap '' INT TERM HUP
  if [ -n "$is_closed" ]; then
    # A job that is left can be waiting for its own call.
    link closed-heavy.sh older-heavy.sh
    rm -f closed-heavy.sh
  fi
  rmdir heavy-switching
}

[ $# = 2 ] || stop "usage: switch.sh drain|finish|give-up FOLDER"
scripts=$(CDPATH='' cd "$(dirname "$0")" && pwd)
# Without links, because a caller can use the real name.
CDPATH='' cd -P "$2" || stop "there is no folder $2"
case $PWD in *[[:space:]]*) stop "the look for programs needs a folder without spaces in its name" ;; esac
mkdir heavy-switching || stop "another switch.sh is at work. If it was killed, remove $PWD/heavy-switching"
trap end EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

case $1 in
drain)
  queue=$(whose heavy.sh)
  [ "$queue" != drain ] || stop "new calls wait already"
  check_the_other "$queue"
  rm -f closed-heavy.sh
  link heavy.sh older-heavy.sh
  copy drain.sh heavy.sh
  echo "New calls wait now. Once $PWD/heavy.sh --status shows no job: $0 finish $PWD"
  ;;
finish)
  [ "$(whose heavy.sh)" = drain ] || stop "new calls do not wait. Begin with drain"
  # If a finish was killed, it is closed already.
  [ "$(whose older-heavy.sh)" = drain ] || link older-heavy.sh closed-heavy.sh
  queue=$(whose closed-heavy.sh)
  case $queue in older | heavy) is_closed=yes ;; esac
  check_the_other "$queue"

  # From here on, nothing can come to the queue in use. Before, it would be of no use to look: a call can be on its way unseen.
  copy drain.sh older-heavy.sh

  # In this order. A shell that has the script open becomes a program of the queue, and if that is killed, its job can go on.
  exec 9< closed-heavy.sh
  shells=$(exec 9<&-; lsof -t closed-heavy.sh 2> /dev/null) || true
  exec 9<&-
  # This shell had it open too. If lsof does not see that, it sees nothing.
  case " $(echo $shells) " in *" $$ "*) ;; *) stop "lsof does not work here" ;; esac
  [ "$shells" = "$$" ] || left "These have the script of the queue open:" "$shells"

  # Not all that have the name somewhere in their arguments, as an agent can. An editor that was started with a heavy.py, or one of
  # another folder, still counts: to wait for too much is safe.
  case $queue in
    older) programs=$(pgrep -f '^[^ ]+ (-[^ ]+ )*[^ ]*heavy\.py( |$)') || [ $? = 1 ] || stop "pgrep does not work here" ;;
    heavy) programs=$(pgrep -x heavy) || [ $? = 1 ] || stop "pgrep does not work here" ;;
  esac
  [ -z "$programs" ] || left "These programs of the queue run:" "$programs"

  told=$(./closed-heavy.sh --status) || stop "the queue in use does not say what runs"
  case $told in
    *"
"*) left "The queue itself says: $told" "" ;;
    "reserved: 0 "*) ;;
    *) left "The queue itself says: $told" "" ;;
  esac

  # Nobody may open it again now, whatever happens.
  is_closed=
  case $queue in
    older)
      link closed-heavy.sh before-heavy.sh
      copy heavy.sh heavy.sh
      echo "$PWD/heavy.sh calls heavy now"
      ;;
    heavy)
      link before-heavy.sh heavy.sh
      echo "$PWD/heavy.sh calls the older queue now"
      ;;
  esac
  rm -f closed-heavy.sh
  ;;
give-up)
  case $(whose heavy.sh) in older | heavy) stop "new calls do not wait, so there is nothing to give up" ;; esac
  case $(whose older-heavy.sh)-$(whose closed-heavy.sh) in drain-older | drain-heavy) link closed-heavy.sh older-heavy.sh ;; esac
  case $(whose older-heavy.sh) in older | heavy) ;; *) stop "older-heavy.sh is not the script of a queue" ;; esac
  link older-heavy.sh heavy.sh
  rm -f closed-heavy.sh
  echo "$PWD/heavy.sh calls the same queue as before"
  ;;
*) stop "usage: switch.sh drain|finish|give-up FOLDER" ;;
esac
