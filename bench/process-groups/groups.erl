%% 20,000 groups of 100 processes, each group answering to a process of its own.
-module(groups).
-export([main/0]).

main() ->
    T = erlang:monotonic_time(millisecond),
    Main = self(),
    start(Main, 20000),
    Sum = collect(20000, 0),
    io:format("~p in ~p ms~n", [Sum, erlang:monotonic_time(millisecond) - T]),
    halt().

start(_, 0) -> ok;
start(Main, G) -> spawn(fun() -> group(Main) end), start(Main, G - 1).

group(Main) ->
    Me = self(),
    workers(Me, 0),
    Main ! collect(100, 0).

workers(_, 100) -> ok;
workers(Me, I) -> spawn(fun() -> Me ! I rem 7 end), workers(Me, I + 1).

collect(0, S) -> S;
collect(K, S) -> receive V -> collect(K - 1, S + V) end.
