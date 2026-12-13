# JSON over minimal HTTP/1.1 keep-alive; one process per connection.
defmodule Server do
  def start do
    {:ok, l} = :gen_tcp.listen(8084, [:binary, packet: :raw, active: false, reuseaddr: true, backlog: 4096, nodelay: true])
    accept(l)
  end

  defp accept(l) do
    case :gen_tcp.accept(l) do
      {:ok, s} ->
        pid = spawn(fn -> receive do :ready -> loop(s) end end)
        :ok = :gen_tcp.controlling_process(s, pid)
        send(pid, :ready)
      # e.g. a client gave up before we accepted
      {:error, _} -> :ok
    end
    accept(l)
  end

  defp loop(s) do
    case :gen_tcp.recv(s, 0) do
      {:ok, data} ->
        [_method, rest] = :binary.split(data, " ")
        [path | _] = :binary.split(rest, " ")
        case :gen_tcp.send(s, route(path)) do
          :ok -> loop(s)
          _ -> :gen_tcp.close(s)
        end
      _ -> :gen_tcp.close(s)
    end
  end

  defp route("/"), do: respond("200 OK", ~s({"message": "Hello from BinX!", "version": 1}))
  defp route("/health"), do: respond("200 OK", ~s({"status": "ok"}))
  defp route(_), do: respond("404 Not Found", ~s({"error": "not found"}))

  defp respond(status, body) do
    ["HTTP/1.1 ", status, "\r\nContent-Type: application/json\r\nContent-Length: ",
     Integer.to_string(byte_size(body)), "\r\n\r\n", body]
  end
end

Server.start()
