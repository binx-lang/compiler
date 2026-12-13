%% 1,000,000 processes, all alive and waiting at once, then released.
-module(million).
-export([main/0]).

main() ->
    N = 1000000,
    Self = self(),
    T0 = erlang:monotonic_time(millisecond),
    Pids = [spawn(fun() -> receive go -> Self ! {done, I} end end) || I <- lists:seq(0, N - 1)],
    T1 = erlang:monotonic_time(millisecond),
    timer:sleep(500),
    [P ! go || P <- Pids],
    Sum = collect(N, 0),
    T2 = erlang:monotonic_time(millisecond),
    io:format("spawned ~p in ~p ms, all finished ~p ms later, sum = ~p~n", [N, T1 - T0, T2 - T1 - 500, Sum]),
    halt().

collect(0, S) -> S;
collect(K, S) -> receive {done, I} -> collect(K - 1, S + I) end.
