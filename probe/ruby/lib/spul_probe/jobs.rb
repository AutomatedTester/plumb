# frozen_string_literal: true

require_relative "trace"

module SpulProbe
  # The jobs this process has queued and runs. A job is work from when it is
  # queued until it starts, and while it runs; each step is recorded in the
  # trace the job was queued in, which it also runs in.
  class Jobs
    # Where a thread keeps the job it is running.
    RUNNING = :spul_job

    # A job running. `error` is what went wrong in it, where what runs it
    # keeps that to itself (Active Job's retry_on does).
    Run = Struct.new(:job, :error)

    def initialize(probe)
      @probe = probe
      @lock = Mutex.new
      # [queue, id] => [what ends its work, its trace], until it starts here.
      # One that starts in another process stays: the daemon, which hears of
      # both, stops counting it.
      @waiting = {}
      @running = Hash.new(0)
    end

    # Queued to run now, or not before `at`, in milliseconds since 1970. It
    # is no work until then.
    def queued(job, at: nil)
      trace = Trace.current
      if at && at > @probe.wall
        # Nobody moves a real clock on to it.
        @probe.clock&.at(at) { wait(job, trace) }
      elsif again?(job) || !@lock.synchronize { @running.key?(job.key) }
        wait(job, trace)
      end
      record(job, "queued", trace)
    end

    # Notes what went wrong in the job with this id, if it is the one the
    # calling thread runs.
    def went_wrong(id, error)
      run = Thread.current[RUNNING]
      run.error = error if run&.job&.id == id
    end

    # Runs the job in the trace it was queued in: `trace`, where the queue
    # carried it, or the one kept here.
    def run(job, trace: nil)
      waiting = @lock.synchronize do
        @running[job.key] += 1
        @waiting.delete(job.key)
      end
      trace ||= waiting ? waiting.last : Trace.current
      # It is work before it stops waiting, so the service is never idle in
      # between.
      finish = add(job, trace)
      waiting&.first&.call
      record(job, "started", trace)
      run = Run.new(job)
      result = Trace.in(trace) { running(run) { yield } }
      ended(run, trace)
      result
    rescue Exception => e
      run.error = e
      ended(run, trace)
      raise
    ensure
      @lock.synchronize { @running.delete(job.key) if (@running[job.key] -= 1) < 1 }
      finish&.call
    end

    private

    # Waiting to run. A worker may have claimed a job before the application
    # says that it is queued: then it does not wait. But one that its own run
    # queues is to run again.
    def again?(job) = Thread.current[RUNNING]&.job&.key == job.key

    def wait(job, trace)
      finish = add(job, trace, queued: true)
      before = @lock.synchronize { @waiting[job.key].tap { @waiting[job.key] = [finish, trace] } }
      before&.first&.call
    end

    def running(run)
      thread = Thread.current
      before = thread[RUNNING]
      thread[RUNNING] = run
      yield
    ensure
      thread[RUNNING] = before
    end

    def ended(run, trace)
      error = run.error
      return record(run.job, "finished", trace) unless error

      record(run.job, "failed", trace, error: error.message.to_s.empty? ? error.class.name : error.message.to_s)
    end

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
