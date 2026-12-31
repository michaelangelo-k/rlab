# Recording and replay

A recording contains the selected input documents, compiled timing decisions,
traffic pattern, aggregate report and study evidence, events, metric buckets
and checkpoints. Treat recordings as private. They include the input text.

[The writer](../../src/recording.rs) builds a private sibling file in one
SQLite transaction. An unsigned big-endian timestamp key retains numeric
ordering beyond the signed range. Each block has a checksum tied to the
input fingerprint, kind and position. A missing or corrupt block produces an
error. Publish only after the replay matches the selected result and the
transaction succeeds. An existing output is never replaced.

A checkpoint represents the world before execution at its timestamp.
An inspection resumes there and processes events through the target time.
For a failed request, identify the recorded logical operation, then locate
the latest checkpoint preceding the root's launch by binary search over
checkpoint numbers. Continue through the last outstanding child release.
The event selected as the anchor must occur in that replay. Changing storage
frequency can change read cost without changing which root is inspectable.

Bucket boundaries are observation points. Counts add. Occupancy is the
time integral of a gauge, divided by elapsed time for a mean. An instantaneous
transition can increase a peak without contributing any area. Arbitrary
sub-buckets are reconstructed by replay. [Tests](../../tests/recordings.rs)
exercise copies, corrupt blocks, arbitrary ranges and direct frame equality.

## Matching saved runs

The [comparison](../../src/query.rs) checks the selected scenario's
executable streams and calls. Each receiving operation must have the same
stable ID and protocol. Changing an HTTP route to a PostgreSQL operation
while retaining its ID cannot establish that an HTTP failure was resolved.

A disturbance can be shared even when it changes only one deployment.
For example, limit both deployments to one worker during the first
millisecond. A two-worker deployment schedules a reduction and a release.
A one-worker deployment skips both transitions. The compiler retains
that limit for comparison and merges adjacent equal intervals before
deciding which transitions to skip. An ineffective latency multiplier
of one has no effect in either deployment and can be dropped.

The [comparison tests](../../tests/comparison.rs) send ten requests one
millisecond apart, each holding one worker for two milliseconds. With no
waiting room, two workers serve all ten and one worker rejects five.
Both live and saved comparisons identify the same regression, including
when the shared limit is split into two half-millisecond intervals.

## Comparing saved runs

The recording stores a sorted block of failed logical root IDs outside the
checkpoints. Compare the selected requests in these two files. Each file
can contain evidence from a different comparison against a pinned scene.
Using that evidence to compute the delta between the files would answer
a different question.

Join the failure sets only for matching traffic, simulated routes and timing
assumptions. Store at most two million failed IDs per recording. If either
set is incomplete, report unavailable counts unless a zero or universal
failure set determines the difference exactly. A missing or corrupt block
is an error. For each matching objective, align windows by both boundaries
and require sufficient evidence in the passing window.

With one worker, four starts one millisecond apart and no queue, increasing
a fixed 2 ms response to 3 ms changes the failed ordinals from {1, 3} to
{1, 2}. There are two failures in each recording, one new failure and one
recovery. With a zero-failure objective in each millisecond, [the control](../../tests/representation.rs)
checks the regression in [2, 3) and recovery in [3, 4). The aggregate
objective fails both times. The recorded result exposes both changes.
