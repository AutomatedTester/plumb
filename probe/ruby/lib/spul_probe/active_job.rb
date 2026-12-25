# frozen_string_literal: true

require_relative "constants"
require_relative "jobs"
require_relative "trace"

module SpulProbe
  # The jobs Active Job queues and runs, whichever queue it uses: a job
  # carries the trace it was queued in along with its arguments, so it runs in
  # that trace in another process too.
  module ActiveJob
    TRACE = "spul_traceparent"

    def self.queued(job)
      return unless job.successfully_enqueued? && job.enqueue_error.nil?

      found = Job.new(job.queue_name || "default", job.class.name || "job", job.job_id)
      Service.current&.jobs&.queued(found, at: job.scheduled_at && (job.scheduled_at.to_f * 1000.0))
    end

    module Core
      def serialize
        trace = Trace.current
        trace ? super.merge(TRACE => trace.header) : super
      end
    end

    # What hands a job to its queue, once any transaction it waits for has
    # been committed.
    module Enqueuing
      private

      def raw_enqueue
        super.tap { ActiveJob.queued(self) }
      end
    end

    module PerformAllLater
      def perform_all_later(*jobs)
        jobs = jobs.flatten
        super(jobs).tap { jobs.each { |job| ActiveJob.queued(job) } }
      end
    end

    # Runs what a queue has handed back.
    module Execute
      def execute(data)
        probe = Service.current
        return super unless probe&.connected?

        job = Job.new(data["queue_name"] || "default", data["job_class"], data["job_id"])
        probe.jobs.run(job, trace: Trace.parse(data[TRACE])) { super }
      end
    end

    module Execution
      private

      def _perform_job
        super
      rescue Exception => e
        Service.current&.jobs&.went_wrong(job_id, e)
        raise
      end
    end

    def self.install
      Constants.on("ActiveJob") { |jobs| jobs.singleton_class.prepend(PerformAllLater) }
      Constants.on("ActiveJob::Core") { |core| core.prepend(Core) }
      Constants.on("ActiveJob::Enqueuing") { |enqueuing| enqueuing.prepend(Enqueuing) }
      Constants.on("ActiveJob::Execution") { |execution| execution.prepend(Execution) }
      Constants.on("ActiveJob::Execution::ClassMethods") { |methods| methods.prepend(Execute) }
    end
  end
end
