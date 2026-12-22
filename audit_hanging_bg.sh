#!/bin/bash

# Audit long-running processes owned by the current user

jobs

while read -r pid etime args; do
    case "$args" in
        *audit_hanging_bg.sh*|"ps -u "*|"awk "*) continue ;;
    esac
    if [[ "$etime" =~ ^([0-9]+-)?[0-9]{2,}:[0-9]{2}:[0-9]{2}$ ]]; then
        echo "Process $pid ($etime): $args"
    fi
done < <(ps -u "$USER" -o pid=,etime=,args= --sort=-etime)
