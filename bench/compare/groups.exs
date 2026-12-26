# 20,000 groups of 100 processes, each group answering to a process of its own.
defmodule Groups do
  def collect(0, s), do: s
  def collect(k, s), do: receive(do: (v -> collect(k - 1, s + v)))

  def group(main) do
    me = self()
    Enum.each(0..99, fn i -> spawn(fn -> send(me, rem(i, 7)) end) end)
    send(main, collect(100, 0))
  end

  def main do
    t = System.monotonic_time(:millisecond)
    me = self()
    Enum.each(1..20_000, fn _ -> spawn(fn -> group(me) end) end)
    sum = collect(20_000, 0)
    IO.puts("#{sum} in #{System.monotonic_time(:millisecond) - t} ms")
  end
end

Groups.main()
