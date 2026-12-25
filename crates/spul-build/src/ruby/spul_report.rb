# frozen_string_literal: true

# Writes down each Minitest or RSpec case as it ends, for Spul to read: a
# line of JSON in the directory SPUL_RUBY_REPORT names. Spul loads it with
# RUBYOPT, so that a project's own command runs its tests and the project
# needs no reporter gem. Every Ruby process the command starts loads it, and
# most run no tests.
module SpulReport
  DIR = ENV["SPUL_RUBY_REPORT"]

  class << self
    def write(line)
      require "json"
      line = line.transform_values { |v| v.is_a?(String) ? v.dup.force_encoding("UTF-8").scrub : v }
      # A file for each process: a Rakefile can run several.
      File.open(File.join(DIR, "#{Process.pid}.jsonl"), "a") { |f| f.puts(JSON.generate(line)) }
    end

    # Says that a framework Spul can read ran, even if it had no tests.
    def ran(framework)
      write("ran" => framework)
    end

    def one_line(text)
      text.to_s.dup.force_encoding("UTF-8").scrub.gsub(/\e\[[\d;]*m/, "").strip.gsub(/\s*\n\s*/, " ")
    end
  end

  # Stands beside Minitest's own reporters.
  class MinitestReporter
    def start = nil
    def prerecord(_klass, _name) = nil
    def report = nil
    def passed? = true

    def record(result)
      # Before Minitest 5.11 the test itself is what is recorded.
      klass = result.respond_to?(:klass) ? result.klass : result.class.name
      outcome =
        if result.passed? then "pass"
        elsif result.skipped? then "skipped"
        else "fail"
        end
      SpulReport.write(
        "name" => "#{klass}##{result.name}",
        "outcome" => outcome,
        "reason" => (reason(result.failure) if result.failure)
      )
    end

    private
      def reason(failure)
        error = failure.respond_to?(:error) ? failure.error : failure
        said = SpulReport.one_line(error.message)
        # An assertion says all there is; an error is known by its class.
        error.is_a?(Minitest::Assertion) ? said : "#{error.class}: #{said}"
      end
  end

  # Minitest makes its reporters just before it calls this, in every version
  # from 5 on, plugins or none.
  module Joined
    def init_plugins(options)
      super
      SpulReport.ran("minitest")
      reporter << MinitestReporter.new
    end
  end

  # Tells when Minitest is there: nothing is loaded yet when this file is.
  module Watch
    def const_added(name)
      super
      return unless name == :Minitest && equal?(Object)

      Minitest.singleton_class.prepend(Joined)
    end
  end
end

Object.singleton_class.prepend(SpulReport::Watch) if SpulReport::DIR
