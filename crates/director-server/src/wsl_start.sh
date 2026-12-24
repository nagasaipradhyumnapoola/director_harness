#!/bin/sh
# Starts an agent in a Linux of WSL. Director says which one and with what in
# variables: a command line would not arrive as it was sent.
bin=${0%/*}
if [ -z "$DIRECTOR_LOGIN" ]; then
  # As in the user's own shell, where most are put on the PATH.
  export DIRECTOR_LOGIN=1
  case $SHELL in
    */bash | */zsh) exec "$SHELL" -lic 'exec /bin/sh "$0"' "$0" ;;
    *) exec /bin/sh -lc 'exec /bin/sh "$0"' "$0" ;;
  esac
fi

look() {
  found=
  IFS=:
  for d in $PATH; do
    # What is installed in Windows would run outside.
    case $d in /mnt/[a-z]/*) continue ;; esac
    if [ -f "$d/$1" ] && [ -x "$d/$1" ]; then
      found=$d/$1
      break
    fi
  done
  unset IFS
}
set -f
if [ -n "$DIRECTOR_LOOK" ]; then
  for a in $DIRECTOR_LOOK; do
    look "$a"
    [ -z "$found" ] || echo "director-has:$a"
  done
  exit 0
fi
look "$DIRECTOR_AGENT"
set +f
if [ -z "$found" ]; then
  echo "$DIRECTOR_AGENT is not installed in ${WSL_DISTRO_NAME:-this Linux}."
  echo "Install it and sign in to it there, then start it again."
  exit 127
fi

# Each Git setting as if it came with the command.
n=0
give() {
  export "GIT_CONFIG_KEY_$n=$1" "GIT_CONFIG_VALUE_$n=$2"
  n=$((n + 1))
  export GIT_CONFIG_COUNT=$n
}
[ -n "$DIRECTOR_GIT_CRLF" ] && give core.autocrlf "$DIRECTOR_GIT_CRLF"
# From in here the other workspaces look as if they were gone.
give gc.worktreePruneExpire never
[ -n "$DIRECTOR_GIT_NAME" ] && ! git config user.name >/dev/null 2>&1 && give user.name "$DIRECTOR_GIT_NAME"
[ -n "$DIRECTOR_GIT_EMAIL" ] && ! git config user.email >/dev/null 2>&1 && give user.email "$DIRECTOR_GIT_EMAIL"
DIRECTOR_GIT=$(command -v git)
export DIRECTOR_GIT
export PATH="$bin:$PATH"

alone=
if [ -n "$DIRECTOR_ALONE" ] && "$found" --help </dev/null 2>/dev/null | grep -q -e "$DIRECTOR_ALONE"; then
  alone=$DIRECTOR_ALONE
fi
tell=$DIRECTOR_TELL
if grep -qs '^[[:space:]]*notify[[:space:]]*=' "${CODEX_HOME:-$HOME/.codex}/config.toml"; then
  tell=
fi
eval "set -- $DIRECTOR_RUN"
unset DIRECTOR_LOGIN DIRECTOR_RUN DIRECTOR_AGENT DIRECTOR_ALONE DIRECTOR_TELL
unset DIRECTOR_GIT_CRLF DIRECTOR_GIT_NAME DIRECTOR_GIT_EMAIL
exec "$found" "$@"
