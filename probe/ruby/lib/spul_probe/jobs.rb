# frozen_string_literal: true

require_relative "trace"

module SpulProbe
  # The jobs this process has queued and runs. A job is work from when it is
  # queued until it starts, and while it runs; each step is recorded in the
  # trace the job was queued in, which it also runs in.
  class Jobs
    def initialize(probe)
      @probe = probe
      @lock = Mutex.new
      # [queue, id] => [what ends its work, its trace], until it starts here.
      # One that starts in another process stays: the daemon, which hears of
      # both, stops counting it.
      @waiting = {}
      @running = Hash.new(0)
    end

    def queued(job)
      trace = Trace.current
      # A worker may have claimed it before the application said so.
      unless @lock.synchronize { @running.key?(job.key) }
        finish = add(job, trace, queued: true)
        before = @lock.synchronize { @waiting[job.key].tap { @waiting[job.key] = [finish, trace] } }
        before&.first&.call
      end
      record(job, "queued", trace)
    end

    def run(job)
      waiting = @lock.synchronize do
        @running[job.key] += 1
        @waiting.delete(job.key)
      end
      trace = waiting ? waiting.last : Trace.current
      # It is work before it stops waiting, so the service is never idle in
      # between.
      finish = add(job, trace)
      waiting&.first&.call
      record(job, "started", trace)
      result = Trace.in(trace) { yield }
      record(job, "finished", trace)
      result
    rescue Exception => e # rubocop:disable Lint/RescueException -- raised again
      record(job, "failed", trace, error: e.message.to_s.empty? ? e.class.name : e.message)
      raise
    ensure
      @lock.synchronize { @running.delete(job.key) if (@running[job.key] -= 1) < 1 }
      finish&.call
    end

    private

    def add(job, trace, **rest)
      @probe.work.add("job", job.key.join(" "), detail: job.kind, trace_id: trace&.trace_id, **rest)
    end

    def record(job, phase, trace, **rest)
      @probe.record({ kind: "job", phase:, queue: job.queue, job: job.kind, id: job.id, **rest }, trace)
    end
  end

  # One job, as the application names it.
  class Job
    attr_reader :queue, :kind, :id

    def initialize(queue, kind, id)
      @queue, @kind, @id = [queue, kind, id].map(&:to_s)
      raise ArgumentError, "a job needs a queue, a kind and an id" if [@queue, @kind, @id].any?(&:empty?)
    end

    def key = [queue, id]

    # Call this once it is queued.
    def queued
      jobs&.queued(self)
      self
    end

    # Runs the job, which is what the block does.
    def run(&)
      found = jobs
      found ? found.run(self, &) : yield
    end

    private

    def jobs = (probe = Service.current)&.connected? ? probe.jobs : nil
  end
end
