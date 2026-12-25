# frozen_string_literal: true

module SpulProbe
  # The service's pending work (`ServiceWork`), safe from any thread.
  class Work
    # `changed` is called, on the thread that changed it, after each change.
    def initialize(periodic, &changed)
      @periodic = periodic
      @changed = changed
      @items = {}.compare_by_identity
      @lock = Mutex.new
    end

    # Adds an item. The proc this returns ends it, once.
    def add(kind, id, detail: nil, periodic: nil, queued: nil, trace_id: nil)
      item = { kind:, id:, detail:, periodic:, queued:, trace_id: }.compact.freeze
      key = Object.new
      @lock.synchronize { @items[key] = item }
      @changed.call
      lambda do
        @changed.call if @lock.synchronize { @items.delete(key) }
        nil
      end
    end

    # Work the application declares, periodic when it has the name of the
    # service's periodic work.
    def declare(id, detail)
      id = id.to_s
      raise ArgumentError, "declare needs a non-empty id" if id.empty?

      add("other", id, detail: detail&.to_s, periodic: @periodic.include?(id) || nil)
    end

    def items
      @lock.synchronize { @items.values }
    end
  end
end
