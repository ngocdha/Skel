#!/bin/sh
# Stands in for one run of a panel in the window's tests. The script is what it does, and the file
# in which it keeps what it saw.
IFS= read -r input
script=${input#*'"script":"'}
script=${script%%'"'*}
sees=${input##*'"sees":'}
sees=${sees%\}}
printf '%s\n' "$sees" >>"${script#* }"
case ${script%% *} in
hang) exec sleep 60 ;;
slow) sleep 0.3 ;;
fail) printf '{"Err":"it broke"}' && exit ;;
silent) exit 3 ;;
esac
printf '{"Ok":[{"text":"%s"}]}' "$sees"
