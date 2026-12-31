# Checkpoint storage and replay

On the [benchmark host](README.md) the proposed timeout run gave these
file sizes. All three recordings returned byte-identical JSON at 406 ms.
The frame includes an abandoned operation still holding a remote worker.

| Checkpoint interval | Bytes |
| ---: | ---: |
| 10 ms | 1,040,384 |
| 100 ms | 626,688 |
| 1,000 ms | 581,632 |

To repeat, build the release binary, add it to PATH and run the following
from `examples/timeout`. The simulated regression exits 1.

```sh
out=$(mktemp -d)
for interval in 10 100 1000
do
  file="$out/$interval.rlab"
  rlab run proposed.yaml scenarios.yaml invariants.yaml --baseline-scene scene.yaml --record "$file" --bucket 10ms --checkpoint "${interval}ms" --json > "$out/$interval.json"
  test "$?" -eq 1 || exit 1
  wc -c "$file"
  rlab inspect "$file" --at 406ms --json > "$out/$interval.frame"
done
cmp "$out/10.frame" "$out/100.frame"
cmp "$out/10.frame" "$out/1000.frame"
```

Elapsed time, live operations and partially accumulated objective windows
all affect checkpoint cost. A shorter interval reduces the work needed
to resume near a target time. The [recording suite](../../tests/recordings.rs)
also checks boundaries, integrity and the end of the drain.
