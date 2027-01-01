#!/bin/sh
# Check the complete request and the serial across consecutive calls.
set -eu
while read -r verb serial op arg; do
    case "$verb $serial $op $arg" in
        "call 1 ZGVtby5yb3c= i:7") reply='result_ok_int 42' ;;
        "call 2 ZGVtby5yb3c= i:8") reply='result_err bWlzc2luZw== cm93IDg=' ;;
        "call 3 ZGVtby5yb3c= i:9") reply='result_err dW5rbm93bg== cm93IDk=' ;;
        *) exit 1 ;;
    esac
    printf 'reply %s 1 %s\n' "$serial" "$reply"
done
