#!/usr/bin/env bash
# Runs on the home machine before every job (ACTIONS_RUNNER_HOOK_JOB_STARTED).
# A pull request can rewrite a workflow to target this runner; it cannot change this file.
#
# Exiting non-zero is not enough: steps marked `if: always()` would still run.
# So a refused job kills its worker process, which is this script's parent.

allowed() {
    [ "$GITHUB_REPOSITORY" = "jumabek-dev/jumabek" ] || return 1
    case "$GITHUB_EVENT_NAME" in
        push | workflow_dispatch) ;;
        *) return 1 ;;
    esac
    case "$GITHUB_REF" in
        refs/heads/main | refs/tags/*) return 0 ;;
        *) return 1 ;;
    esac
}

if allowed; then
    echo "runner guard: allowed $GITHUB_EVENT_NAME on $GITHUB_REF"
    exit 0
fi

echo "::error::runner guard: refused $GITHUB_EVENT_NAME on $GITHUB_REF from $GITHUB_REPOSITORY"
sleep 3 # let the line above reach the job log
kill -9 "$PPID"
exit 1
