%% JSON over minimal HTTP/1.1 keep-alive; one process per connection.
-module(server).
-export([start/0]).

start() ->
    {ok, L} = gen_tcp:listen(8083, [binary, {packet, raw}, {active, false}, {reuseaddr, true},
                                    {backlog, 4096}, {nodelay, true}]),
    accept(L).

accept(L) ->
    case gen_tcp:accept(L) of
        {ok, S} ->
            Pid = spawn(fun() -> receive ready -> loop(S) end end),
            ok = gen_tcp:controlling_process(S, Pid),
            Pid ! ready;
        {error, _} -> ok  % e.g. a client gave up before we accepted
    end,
    accept(L).

loop(S) ->
    case gen_tcp:recv(S, 0) of
        {ok, Data} ->
            [_Method, Rest] = binary:split(Data, <<" ">>),
            [Path | _] = binary:split(Rest, <<" ">>),
            case gen_tcp:send(S, route(Path)) of
                ok -> loop(S);
                _ -> gen_tcp:close(S)
            end;
        _ -> gen_tcp:close(S)
    end.

route(<<"/">>) -> respond(<<"200 OK">>, <<"{\"message\": \"Hello from BinX!\", \"version\": 1}">>);
route(<<"/health">>) -> respond(<<"200 OK">>, <<"{\"status\": \"ok\"}">>);
route(_) -> respond(<<"404 Not Found">>, <<"{\"error\": \"not found\"}">>).

respond(Status, Body) ->
    [<<"HTTP/1.1 ">>, Status, <<"\r\nContent-Type: application/json\r\nContent-Length: ">>,
     integer_to_binary(byte_size(Body)), <<"\r\n\r\n">>, Body].
