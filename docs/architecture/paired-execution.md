# Comparing two deployments

RLab runs each pair with the same traffic pattern, repetition and
disturbance intervals. It [fits schedules](calibration.md) to the original
deployment and applies each one to the corresponding operations in both
deployments, preserving any changes to the candidate's measured profiles.

Suppose a shorter timeout causes a retry. The extra call can occupy a
worker that another request needs. The other request keeps its external
arrival time and timing draw even if it has to wait longer for a worker.
RLab [addresses each draw](explicit-inputs.md#addressing-a-draw)
by purpose and stable identity so corresponding events use common random
numbers. [Glasserman and Yao](https://business.columbia.edu/faculty/research/some-guidelines-and-guarantees-common-random-numbers)
discuss this technique for comparing simulations.

## Traffic patterns

A rate alone leaves the spacing of requests unknown. In wide-area traces,
[Paxson and Floyd](https://www.icir.org/vern/papers/poisson.TON.pdf) found
that a Poisson model fit some arrival processes and understated the
burstiness of others. RLab tests three assumptions about spacing. All
three use an open workload. A slow reply cannot postpone the next
external request. [Schroeder et al.](https://www.usenix.org/legacy/event/nsdi06/tech/full_papers/schroeder/schroeder_html/)
explain how this choice can affect observed congestion.

The generator in [traffic.rs](../../src/traffic.rs) accumulates intensity.
At rate r for d picoseconds, the available intensity is r × d. One regular
arrival spends 10¹² units. Carry unused intensity between rate windows,
including through zero-rate intervals. The first Steady run starts at phase
zero. Other phases are keyed by stream. Random approximates −10¹² ln U per
arrival for a pseudorandom uniform draw U. The count can change. Bursty
compresses each regular interval of 10 or 100 ms into half its width.
Additional paired bursts test spacing around a modeled wait or retry.
Bursts preserve the underlying regular count. Rates describe offered demand.

The heap stores at most one arrival per stream. On a collision at the
same ingress the next generated arrival takes the first free picosecond.
Rank ties by a stable draw. Separate actors need no adjustment. Running
out of space before the end of a rate window is an error. Exact protocol
events keep their times and follow the [causal rules](execution.md).

## What the evidence establishes

For a fixed traffic pattern, compare the sets of failed external requests B
and C. Newly failed requests are C ∖ B. Recoveries are B ∖ C. The net change
is their count difference. Two equal totals can hide both. Separately compare
the same objectives and the same windows. A missing or changed objective,
insufficient samples and a change of workload cannot establish a recovery.

Report the results per run, including targeted probes. A counterexample
establishes that a failure can occur. Eight repetitions per pattern do not
exhaust the possible arrival times. Do not interpret the fraction of these
runs failing as a deployment probability. See the [comparison rules](../formal/specification.md#comparing-traffic-patterns)
and [implementation](../../src/paired.rs).

## Can every arrival get a worker immediately?

Consider one initially free pool of $W$ workers. Each admitted request
holds a worker for at most $h > 0$. Let $A(t)$ count arrivals through time
$t$. The [worker bound](../../src/paired/capacity.rs) checks the peak
over arrival times $t_i$.

$$P = \max_i \bigl(A(t_i)-A(t_i-h)\bigr).$$

The window $(t-h,t]$ includes the new request. An arrival at $t-h$ can
release its worker just in time because completion precedes admission.
Between arrivals the count can only fall. If $P \le W$, every request
can start immediately and at least $W-P$ workers remain free. See the
[proof](../formal/proofs.md#what-does-a-worker-envelope-establish)
and [Le Boudec and Thiran on arrival envelopes](https://leboudec.github.io/netcal/).

For example, the [paired test](../../tests/paired.rs) gives four workers
one request every 10 ms with a 1 ms hold. Each window contains one
arrival, leaving at least three workers free. If the maximum hold is
zero, RLab counts the current arrival separately because it still needs
an instantaneous grant.

The bound covers only the selected run and pool. Every attempt using
that pool must count, including work continuing after a caller gives up.
RLab restricts the check to one replica with fixed holding times, direct
external traffic, no incoming internal calls, no calls from the entry
routes and no events on the actor. It checks at most one million external
requests and one million rate samples. A measured peak in one pattern
cannot bound other possible bursts.
