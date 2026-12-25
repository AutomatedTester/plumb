# frozen_string_literal: true

# Not for merging: says what two tests that fail on Windows meet there.
require "minitest/autorun"
require "socket"
require "timeout"
require_relative "fake_daemon"
require_relative "postgres_server"
require_relative "../lib/spul_probe/connection"

class TrialTest < Minitest::Test
  # Work#during as it is, noting each step it takes.
  STEPS = <<~'RUBY'
    class SpulProbe::Work
      STEPS = []
      def during(kind, id, **rest)
        finish = nil
        STEPS.clear
        STEPS << :begin
        SpulProbe::Work.uninterrupted { STEPS << :adding; finish = add(kind, id, **rest); STEPS << :added }
        STEPS << :yield
        yield
      rescue Exception => e
        STEPS << [:raised, e.class, e.backtrace&.first(3)]
        raise
      ensure
        STEPS << [:ensure, finish.nil?]
        finish&.call
        STEPS << :finished
      end
      def add(kind, id, detail: nil, periodic: nil, queued: nil, trace_id: nil)
        item = { kind:, id:, detail:, periodic:, queued:, trace_id: }.compact.freeze
        key = Object.new
        SpulProbe::Work.uninterrupted do
          @lock.synchronize { @items[key] = item }
          STEPS << :inserted
          @changed.call
          STEPS << :told
        end
        lambda do
          STEPS << :called
          SpulProbe::Work.uninterrupted do
            STEPS << :masked
            gone = @lock.synchronize { @items.delete(key) }
            STEPS << [:deleted, !gone.nil?]
            @changed.call if gone
          end
          nil
        end
      end
    end
  RUBY

  LOOP = <<~'RUBY'
    work = SpulProbe::Service.current.work
    leaks = n = 0
    log = []
    stop = false
    Thread.new { $stdin.gets; stop = true }
    until stop
      n += 1
      begin
        Timeout.timeout(0.001 + (n % 13) * 0.001) { loop { act.call } }
      rescue Timeout::Error, StandardError => e
        left = work.items
        if left.any?
          leaks += 1
          log << "LEAK #{n}: #{left.size} left, connected #{SpulProbe.connected?}, #{e.class} from #{e.cause.class} at #{(e.cause || e).backtrace.first(14).join(" < ")}, steps #{SpulProbe::Work::STEPS.inspect if defined?(SpulProbe::Work::STEPS)}"
          work.instance_variable_get(:@items).clear
        end
        after.call
      end
    end
    log.first(5).each { |l| puts l }
    puts "#{leaks} leaks in #{n} rounds", "done"
  RUBY

  def interrupted(name, script, seconds: 25, env: {})
    FakeDaemon.run("$VERBOSE = nil\nrequire 'timeout'\n#{script}\n#{LOOP}", env:) do |daemon, _|
      sleep seconds
      daemon.go_on
      until (line = daemon.line(60)) == "done" || line.nil?
        puts "TRIAL #{name}: #{line}"
      end
    end
  end

  DB = "require 'pg'\ndb = PG.connect(ENV['DATABASE_URL'])\nact = -> { db.exec('SELECT 1') }\nafter = -> { db.reset }"
  NAP = "act = -> { SpulProbe::Service.current.work.during('message', 'nap') { sleep 0.0005 } }\nafter = -> {}"
  BUSY = "act = -> { SpulProbe::Service.current.work.during('message', 'busy') { 200.times { rand } } }\nafter = -> {}"

  def test_nap = interrupted("nap", NAP)
  def test_busy = interrupted("busy", BUSY)
  def test_nap_steps = interrupted("nap, steps", "#{STEPS}\n#{NAP}")
  def test_database = interrupted("database", DB, env: { "DATABASE_URL" => PostgresServer.url })
  def test_database_steps = interrupted("database, steps", "#{STEPS}\n#{DB}", seconds: 60, env: { "DATABASE_URL" => PostgresServer.url })
end
