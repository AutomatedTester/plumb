# frozen_string_literal: true

require_relative "callers"
require_relative "clock"
require_relative "constants"

module SpulProbe
  # Puts a Clock in place of the runtime's: Time.now, Time.new without
  # arguments, Process.clock_gettime, sleep, Date.today and DateTime.now.
  #
  # The core methods are redefined, not prepended to, so that what replaces
  # them later still can: ActiveSupport's travel_to and Timecop redefine the
  # same methods.
  module VirtualTime
    REAL_AT = Time.method(:at).unbind
    REAL_NEW = Time.method(:new).unbind

    CLOCKS = %i[
      CLOCK_MONOTONIC CLOCK_MONOTONIC_RAW CLOCK_MONOTONIC_COARSE CLOCK_BOOTTIME CLOCK_UPTIME_RAW
      CLOCK_MONOTONIC_RAW_APPROX CLOCK_UPTIME_RAW_APPROX
    ].filter_map { |name| Process.const_get(name) if Process.const_defined?(name) }.to_h { |id| [id, :monotonic] }
    CLOCKS[Process::CLOCK_REALTIME] = :wall
    CLOCKS[Process::CLOCK_REALTIME_COARSE] = :wall if Process.const_defined?(:CLOCK_REALTIME_COARSE)
    CLOCKS.freeze

    # Nanoseconds to each unit Process.clock_gettime takes.
    UNITS = {
      nanosecond: ->(ns) { ns },
      microsecond: ->(ns) { ns / 1_000 },
      millisecond: ->(ns) { ns / 1_000_000 },
      second: ->(ns) { ns / 1_000_000_000 },
      float_microsecond: ->(ns) { ns / 1_000.0 },
      float_millisecond: ->(ns) { ns / 1_000_000.0 },
      float_second: ->(ns) { ns / 1_000_000_000.0 },
    }.freeze

    module Today
      def today(start = Date::ITALY)
        now = Time.now
        civil(now.year, now.month, now.day, start)
      end
    end

    module Now
      def now(start = Date::ITALY)
        now = Time.now
        civil(now.year, now.month, now.day, now.hour, now.min, now.sec + now.subsec,
              Rational(now.utc_offset, 86_400), start)
      end
    end

    # Thread#wakeup and Thread#run end a sleep on the clock too.
    module Rousing
      def wakeup
        VirtualTime.clock.rouse(self)
        super
      end

      def run
        VirtualTime.clock.rouse(self)
        super
      end
    end

    module Escaping
      def initialize(...)
        VirtualTime.scheduled(self.class)
        super
      end
    end

    class << self
      attr_reader :clock

      def install(clock, &escaped)
        @clock = clock
        @escaped = escaped
        verbose, $VERBOSE = $VERBOSE, nil
        install_time
        install_process
        install_sleep
        Thread.prepend(Rousing)
        Constants.on("Date") { |date| date.singleton_class.prepend(Today) }
        Constants.on("DateTime") { |datetime| datetime.singleton_class.prepend(Now) }
        report_escapes
      ensure
        $VERBOSE = verbose
      end

      # The clock's time as a `time_class`, in the zone given as `in:`.
      def time(time_class, **zone)
        ns = (@clock.now * 1_000_000).round
        REAL_AT.bind_call(time_class, ns / 1_000_000_000, ns % 1_000_000_000, :nsec, **zone)
      end

      def read(id, unit, path)
        kind = CLOCKS[id]
        convert = UNITS[unit || :float_second]
        if kind.nil? || convert.nil? || (kind == :monotonic && Callers.real_time?(path))
          return Clock::REAL_CLOCK.bind_call(Process, id, unit)
        end

        convert.call(((kind == :wall ? @clock.now : @clock.elapsed) * 1_000_000).round)
      end

      def sleep(receiver, args, path)
        seconds = args.first
        # Forever, now, not a time at all, and naps that are not the
        # application's.
        unless args.size == 1 && seconds.respond_to?(:divmod) && seconds.positive? && !Callers.real_time?(path)
          return Clock::REAL_SLEEP.bind_call(receiver, *args)
        end

        began = @clock.now
        begin
          @clock.sleep(seconds.to_f)
        rescue ThreadError
          # A signal handler may not take the clock's lock.
          Clock::REAL_SLEEP.bind_call(receiver, seconds)
        end
        ((@clock.now - began) / 1000.0).round
      end

      # Reports a timer of concurrent-ruby's that the application, or a
      # library that acts for it, has set.
      def scheduled(timer)
        setter = caller_locations(2).find { |frame| !frame.path&.include?("/concurrent-ruby-") }
        return if Callers.real_time?(setter&.path)

        @escaped.call(timer.name, "runs on real time")
      end

      private

      def install_time
        Time.define_singleton_method(:now) { |**zone| VirtualTime.time(self, **zone) }
        Time.define_singleton_method(:new) do |*args, **options|
          if args.empty? && (options.empty? || options.keys == [:in])
            VirtualTime.time(self, **options)
          else
            REAL_NEW.bind_call(self, *args, **options)
          end
        end
      end

      def install_process
        Process.define_singleton_method(:clock_gettime) do |id, unit = nil|
          VirtualTime.read(id, unit, caller_locations(1, 1)&.first&.path)
        end
      end

      def install_sleep
        Kernel.define_method(:sleep) do |*args|
          VirtualTime.sleep(self, args, caller_locations(1, 1)&.first&.path)
        end
        Kernel.send(:private, :sleep)
        Kernel.define_singleton_method(:sleep) do |*args|
          VirtualTime.sleep(self, args, caller_locations(1, 1)&.first&.path)
        end
      end

      def report_escapes
        Constants.on("EventMachine") { @escaped.call("EventMachine", "its timers run on real time") }
        Constants.on("Concurrent::ScheduledTask") { |task| task.prepend(Escaping) }
        Constants.on("Concurrent::TimerTask") { |task| task.prepend(Escaping) }
      end
    end
  end
end
