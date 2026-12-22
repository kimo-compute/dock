#!/usr/bin/env bash
# Benchmark harness for lanserve: startup, RSS, idle CPU, throughput, listing latency.
# Results are appended to docs/benchmarks.md data tables.
set -u
BIN=/home/z/my-project/dock/target/release/lanserve
ROOT=$(mktemp -d /tmp/lanserve-bench.XXXX)
OUT=/home/z/my-project/dock/bench-results.txt

echo "=== lanserve benchmark run $(date -u +%FT%TZ) ===" > "$OUT"

# 1. Binary size
echo "binary_size_bytes $(stat -c%s $BIN)" >> "$OUT"

# Prepare test data: 256 MiB large file, 1000 small files
dd if=/dev/urandom of=$ROOT/large.bin bs=1M count=256 status=none
mkdir -p $ROOT/small
for i in $(seq 1 1000); do head -c 4096 /dev/urandom > $ROOT/small/f$i.bin; done

# 2. Startup time (5 runs, ms)
for i in 1 2 3 4 5; do
  /usr/bin/time -f "startup_ms %e" -o /tmp/bt.txt $BIN --port 18990 --quiet $ROOT >/dev/null 2>&1 & PID=$!
  sleep 0.3; kill $PID 2>/dev/null; wait $PID 2>/dev/null
  grep startup /tmp/bt.txt >> "$OUT" || echo "startup_ms n/a" >> "$OUT"
done

# 3. Start server for latency/throughput tests
$BIN --port 18991 $ROOT >/dev/null 2>&1 & SERVER=$!
sleep 0.5

# 4. Idle RSS (KiB) and idle CPU (over 3s)
RSS=$(grep VmRSS /proc/$SERVER/status | awk '{print $2}')
echo "idle_rss_kib $RSS" >> "$OUT"
CPU1=$(awk '{print $14+$15}' /proc/$SERVER/stat); sleep 3; CPU2=$(awk '{print $14+$15}' /proc/$SERVER/stat)
echo "idle_cpu_ticks_over_3s $((CPU2-CPU1))" >> "$OUT"

# 5. Directory listing latency (100 sequential requests, ms avg)
S=$(date +%s%N)
for i in $(seq 1 100); do curl -s -o /dev/null http://127.0.0.1:18991/small/; done
E=$(date +%s%N)
echo "listing_latency_ms_avg $(( (E-S)/100000000 ))" >> "$OUT"

# 6. Small-file throughput (500 fetches of 4 KiB)
S=$(date +%s%N)
for i in $(seq 1 500); do curl -s -o /dev/null http://127.0.0.1:18991/small/f1.bin; done
E=$(date +%s%N)
MS=$(( (E-S)/1000000 ))
echo "small_file_500_fetches_ms $MS (4KiB each, sequential)" >> "$OUT"

# 7. Large-file download throughput (256 MiB via curl, 3 runs)
for i in 1 2 3; do
  S=$(date +%s%N)
  curl -s -o /dev/null http://127.0.0.1:18991/large.bin
  E=$(date +%s%N)
  MS=$(( (E-S)/1000000 ))
  echo "large_256MiB_download_ms $MS throughput_MBps $(( 268435456/1024/1024*1000/MS ))" >> "$OUT"
done

# 8. Concurrent downloads: 8 x 32MiB range requests in parallel
S=$(date +%s%N)
for i in $(seq 1 8); do
  curl -s -o /dev/null -H "Range: bytes=$((i*33554432))-$(( (i+1)*33554432-1 ))" http://127.0.0.1:18991/large.bin &
done
wait
E=$(date +%s%N)
MS=$(( (E-S)/1000000 ))
echo "concurrent_8x32MiB_ms $MS" >> "$OUT"

# 9. RSS during a large transfer
( curl -s -o /dev/null http://127.0.0.1:18991/large.bin ) &
sleep 0.4
RSS2=$(grep VmRSS /proc/$SERVER/status | awk '{print $2}')
wait
echo "rss_during_256MiB_transfer_kib $RSS2" >> "$OUT"

kill $SERVER 2>/dev/null
rm -rf "$ROOT"
echo "=== end ===" >> "$OUT"
cat "$OUT"
