#!/bin/sh
# Git in a Linux of WSL, for folders that Git of Windows made: a workspace's
# `.git` says where it belongs as Windows writes it.
git=${DIRECTOR_GIT:-/usr/bin/git}

from=$PWD
sub=
next=
for a; do
  case $next in
    -C) from=$(cd "$from" && cd "$a" && pwd) || exec "$git" "$@" ;;
    -c) ;;
    *)
      case $a in
        -C | -c) next=$a; continue ;;
        -*) continue ;;
      esac
      sub="$sub $a"
      [ "$sub" = " worktree" ] || break
      ;;
  esac
  next=
done
if [ "$sub" = " worktree prune" ]; then
  # Not one of the others can be seen from in here.
  echo "worktree prune is left to Git of Windows, where these were made." >&2
  exit 1
fi

if [ -z "$GIT_DIR" ]; then
  d=$from
  while [ -n "$d" ] && [ ! -e "$d/.git" ]; do d=${d%/*}; done
  if [ -n "$d" ] && [ -f "$d/.git" ]; then
    at=$(sed -n 's/^gitdir: //p' "$d/.git" | tr -d '\r')
    case $at in
      [A-Za-z]:/*)
        if at=$(wslpath -u "$at"); then
          export GIT_DIR="$at" GIT_WORK_TREE="$d"
        fi
        ;;
    esac
  fi
fi
exec "$git" "$@"
