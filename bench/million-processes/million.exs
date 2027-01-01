# 1,000,000 processes, all alive and waiting at once, then released.
n = 1_000_000
me = self()
t0 = System.monotonic_time(:millisecond)
pids = for i <- 0..(n - 1), do: spawn(fn -> receive do :go -> send(me, {:done, i}) end end)
t1 = System.monotonic_time(:millisecond)
Process.sleep(500)
Enum.each(pids, &send(&1, :go))
sum = Enum.reduce(1..n, 0, fn _, acc -> receive do {:done, i} -> acc + i end end)
t2 = System.monotonic_time(:millisecond)
IO.puts("spawned #{n} in #{t1 - t0} ms, all finished #{t2 - t1 - 500} ms later, sum = #{sum}")
