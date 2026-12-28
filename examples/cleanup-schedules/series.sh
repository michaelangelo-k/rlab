#!/bin/sh
# From the RLab project root, pass a cleanup schedule recording and redirect stdout.
set -eu
recording=${1:?usage: sh examples/cleanup-schedules/series.sh FILE.rlab}

series() {
    target/release/rlab series "$recording" --bucket 10000ms --json --metric "$@"
}

{
    target/release/rlab report "$recording" --json
    series simulation.requests
    series route.started --route cleanup.run
    series simulation.failed_requests
    series pool.open_connections --service cleanup --destination permissions --replica 0
    series database.open_connections --service permissions --replica 0
    series database.refused --service permissions --replica 0
} | jq -ser '
    def total: map(.count) | add;
    if length != 7 then error(.[-1].error? // "missing series") else . end |
    .[0][0] as $report | $report.routes["cleanup.run"] as $cleanup |
    .[1:] | map(.points) |
    if (map(map([.start_ms, .end_ms])) | unique | length) != 1
    then error("misaligned series") else . end |

    # Cleanup is an external request. Only user requests fail in these runs.
    . as [$requests, $starts, $failures, $pool, $open, $refusals] |
    if $cleanup.failures != 0 or $cleanup.completed != $cleanup.attempts
    then error("cleanup did not finish successfully") else . end |
    if ($requests | total) != $report.requests or
       ($starts | total) != $cleanup.attempts or
       ($failures | total) != $report.failed_requests or
       ($open | map(.transition_peak) | max) != $report.peak_connections["permissions-0"] or
       ($refusals | total) != ([$report.routes[].reasons.connection_limit // 0] | add)
    then error("series disagree with report") else . end |

    (["start_ms", "end_ms", "user_requests", "cleanup_starts", "failed_user_replies",
      "max_cleanup_connections", "max_open_connections", "connection_limit",
      "at_capacity_ms", "refused_connections"],
     (transpose[] | . as [$all, $starts, $failed, $pool, $db, $refused] |
      [$all.start_ms, $all.end_ms, ($all.count - $starts.count), $starts.count,
       $failed.count, $pool.max, $db.max, $db.capacity, $db.at_capacity_ms, $refused.count]))
    | @csv
'
