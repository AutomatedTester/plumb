# frozen_string_literal: true

require_relative "clock"
require_relative "connection"
require_relative "json"
require_relative "seeded_random"
require_relative "virtual_time"
require_relative "work"

module SpulProbe
  # The probe in one process: its connection to the daemon, the work it
  # reports, what it records and the commands it answers.
  class Service
    NAME = "spul-probe-ruby 0.1.0"
    # The first Ruby the probe supports.
    OLDEST_RUBY = "3.3"
    # How long the probe waits for the daemon before letting the service
    # run without it.
    CONNECT_TIMEOUT_S = 10.0

    class Refused < StandardError; end

    module Fork
      def _fork
        nth = Service.count_fork
        pid = super
        Service.after_fork(nth) if pid.zero?
        pid
      end
    end

    @forks = 0

    class << self
      # The probe in this process, once connected.
      attr_reader :current

      # Connects and installs the probe. Leaves the service unchanged when
      # the variables are missing or the daemon does not welcome the probe.
      def start(env = ENV)
        return unless env["SPUL_PROBE_URL"] && env["SPUL_PROBE_TOKEN"] && env["SPUL_SERVICE"]
        if Gem::Version.new(RUBY_VERSION) < Gem::Version.new(OLDEST_RUBY)
          return warn("spul: the service probe needs Ruby #{OLDEST_RUBY} or later, and this is #{RUBY_VERSION}")
        end

        probe = connect(env) or return
        install(probe)
        @current = probe
        probe.run
      rescue StandardError => e
        # Never stops the service from starting.
        warn("spul: the service probe did not start: #{e.message}")
      end

      def count_fork = @forks += 1

      # A process forked after its parent connected connects on its own, and
      # keeps the clock its parent installed.
      def after_fork(nth)
        parent = @current or return
        @forks = 0
        parent.connection.drop("forked")
        parent.clock&.after_fork
        SeededRandom.after_fork(nth) if parent.clock
        @current = nil
        probe = connect(ENV, clock: parent.clock, escaped: parent.escapes)
        if probe
          @current = probe
          probe.run
        else
          parent.clock&.release
        end
      rescue StandardError => e
        parent&.clock&.release
        warn("spul: the service probe did not start in a forked process: #{e.message}")
      end

      private

      def connect(env, **inherited)
        connection = Connection.open(env["SPUL_PROBE_URL"], CONNECT_TIMEOUT_S)
        connection.send(Json.generate(
                          type: "hello", protocol: 1, service: env["SPUL_SERVICE"],
                          runtime_version: "ruby #{RUBY_VERSION}", pid: Process.pid,
                          token: env["SPUL_PROBE_TOKEN"], probe: NAME
                        ))
        welcome = check(Json.parse(connection.receive))
        connection.timeout = nil
        new(connection, welcome, env["SPUL_SERVICE"], **inherited)
      rescue Refused, Json::ParseError, Connection::Closed, IOError, SystemCallError, SocketError
        connection&.drop("not welcomed")
        nil
      end

      def check(welcome)
        good = welcome.is_a?(Hash) && welcome["type"] == "welcome" &&
               %w[virtual real].include?(welcome["clock"]) &&
               welcome["now_ms"].is_a?(Numeric) && welcome["seed"].is_a?(Integer) &&
               welcome["periodic"].is_a?(Array) && welcome["periodic"].all? { |p| p.is_a?(Hash) && p["name"].is_a?(String) }
        raise Refused unless good

        welcome
      end

      def install(probe)
        if probe.clock
          VirtualTime.install(probe.clock) { |api, detail| current&.escaped(api, detail) }
          SeededRandom.install(probe.seed)
        end
        Process.singleton_class.prepend(Fork)
      end
    end

    attr_reader :connection, :clock, :work, :seed, :escapes

    def initialize(connection, welcome, service, clock: nil, escaped: {})
      @connection = connection
      @service = service
      @seed = welcome["seed"]
      @escapes = escaped.dup
      @flushing = Mutex.new
      @last = nil
      @work = Work.new(welcome["periodic"].map { |p| p["name"] }) { changed }
      return unless welcome["clock"] == "virtual"

      @clock = clock || Clock.new(welcome["now_ms"]) { Service.current&.flush }
      @clock.catch_up(welcome["now_ms"])
    end

    def connected? = !@connection.closed?

    # Reports the work, then answers commands on a thread of its own.
    def run
      flush
      @reader = Thread.new { serve }
      @reader.name = "spul-probe"
      @reader.report_on_exception = false
      # Puma warns of threads a fork would lose; this one starts again there.
      @reader.thread_variable_set(:fork_safe, true)
      self
    end

    # Sends the work when it has changed since it was last sent.
    def flush
      Thread.handle_interrupt(Object => :never) do
        @flushing.synchronize do
          message = { type: "work", items: @work.items, next_due_ms: @clock&.next_due }
          next if message == @last

          @last = message
          send(message)
        end
      end
    end

    # Reports, once, something the clock could not take over.
    def escaped(api, detail)
      return if @escapes[api]

      @escapes[api] = true
      send({ type: "escaped", api:, detail: })
    end

    private

    def changed
      @clock&.progress
      flush
    end

    def send(message)
      @connection.send(Json.generate(message))
    end

    def serve
      loop { answer(@connection.receive) }
    rescue Connection::Closed
      nil
    ensure
      # Nothing else would move the clock now.
      @clock&.release
    end

    def answer(text)
      command = Json.parse(text)
      id = command["id"] if command.is_a?(Hash)
      return unless id.is_a?(Integer)

      result = perform(command)
      # The work the clock's move changed reaches the daemon first.
      flush
      send({ type: "reply", id:, result: })
    rescue Json::ParseError
      nil # Nothing says which command it was.
    rescue StandardError => e
      send({ type: "reply", id:, error: e.message.empty? ? e.class.name : e.message })
    end

    def perform(command)
      case command["type"]
      when "clock.advance"
        raise "the clock is real: there is nothing to advance" unless @clock

        @clock.advance(command["to_ms"])
      when "clock.now"
        @clock ? @clock.state : { now_ms: real_now, fired: 0, pending: 0, next_due_ms: nil }
      else raise "the Ruby probe has no command #{command["type"]}"
      end
    end

    def real_now = Clock::REAL_CLOCK.bind_call(Process, Process::CLOCK_REALTIME, :float_millisecond)
  end
end
