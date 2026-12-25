# frozen_string_literal: true

# Not for merging: says what two tests that fail on Windows meet there.
require "minitest/autorun"
require "socket"
require "timeout"
require_relative "fake_daemon"
require_relative "postgres_server"
require_relative "../lib/spul_probe/connection"

class TrialTest < Minitest::Test
  def now = Process.clock_gettime(Process::CLOCK_MONOTONIC)

  def pair
    server = TCPServer.new("127.0.0.1", 0)
    mine = TCPSocket.new("127.0.0.1", server.addr[1], connect_timeout: 5)
    theirs = server.accept
    yield mine, theirs
  ensure
    [mine, theirs, server].compact.each(&:close)
  end

  def test_sockets
    parts = { "two bytes" => ["\x81\x00".b], "two bytes and none" => ["\x81\x00".b, ""], "none and two bytes" => ["", "\x81\x00".b],
              "two and one" => ["\x81\x01".b, "x"], "none" => [""] }
    parts.each do |what, args|
      %i[main thread].each do |writer|
        %i[wait read].each do |reader|
          pair do |mine, theirs|
            began = now
            write = -> { theirs.write(*args) }
            thread = writer == :thread ? Thread.new(&write) : write.call
            got = begin
              Timeout.timeout(3) do
                ready = reader == :wait ? mine.wait_readable(2) : :none
                ready ? mine.readpartial(100) : "not readable; then #{mine.read_nonblock(100, exception: false).inspect}"
              end
            rescue Timeout::Error, IOError, SystemCallError => e
              e.class
            end
            thread.join if thread.is_a?(Thread)
            puts "TRIAL socket #{what}, #{writer} writes, #{reader}: #{got.inspect} in #{(now - began).round(3)}"
          end
        end
      end
    end
  end

  def test_connection
    [0, 1, 0, 0, 2].each_slice(1).to_a.push([0, 0, 1], [1, 0, 1]).each do |lengths|
      %i[main thread].each do |writer|
        [false, true].each do |small|
        server = TCPServer.new("127.0.0.1", 0)
        server.setsockopt(:SOCKET, :RCVBUF, 4096) if small
        opening = Thread.new { SpulProbe::Connection.open("ws://127.0.0.1:#{server.addr[1]}/", 2) }
        peer = server.accept
        peer.gets("\r\n\r\n")
        peer.write("HTTP/1.1 101 Switching Protocols\r\n\r\n")
        connection = opening.value
        got = lengths.map do |length|
          write = -> { peer.write([0x81, length].pack("CC"), "x" * length) }
          writer == :thread ? Thread.new(&write) : write.call
          connection.receive
        rescue SpulProbe::Connection::Closed => e
          "#{e.message}, buffer #{connection.instance_variable_get(:@buffer).inspect}"
        end
        puts "TRIAL connection #{lengths}, small buffer #{small}, #{writer} writes: #{got.inspect}"
      ensure
        [peer, server].compact.each(&:close)
      end
      end
    end
  end

  def test_interrupted
    skip PostgresServer.missing if PostgresServer.missing
    out = FakeDaemon.run(<<~'RUBY', env: { "DATABASE_URL" => PostgresServer.url }) { |daemon, _| sleep 0.1 until daemon.line(60) == "done" }
      require "pg"
      require "timeout"
      db = PG.connect(ENV["DATABASE_URL"])
      work = SpulProbe::Service.current.work
      leaks = 0
      log = []
      300.times do |i|
        seen = nil
        begin
          Timeout.timeout(0.01) { loop { db.exec("SELECT 1") } }
        rescue Timeout::Error, PG::Error => e
          seen = e
          left = work.items
          log << "#{i} after #{e.class} #{e.message.inspect}: #{left} at #{e.backtrace.first(14).join(" < ")}" if left.any?
          db.reset
        end
        leaks += 1 if work.items.any?
        work.instance_variable_get(:@items).clear
      end
      $stderr.puts "TRIAL leaks #{leaks} of 300", log.first(4).map { |l| "TRIAL #{l}" }
      File.write(ENV.fetch("TRIAL_OUT", "trial.out"), ["TRIAL leaks #{leaks} of 300", *log.first(4)].join("\n"))
      puts "done"
    RUBY
    puts out, File.read("trial.out")
  end
end
