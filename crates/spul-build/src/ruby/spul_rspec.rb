# frozen_string_literal: true

require "spul_report"

# Writes down each RSpec example as it ends, as spul_report.rb says.
class SpulRspec
  RSpec::Core::Formatters.register self, :start, :example_passed, :example_failed, :example_pending

  def initialize(_output) = nil

  def start(_notification)
    SpulReport.ran("rspec")
  end

  def example_passed(notification)
    write(notification.example, "pass")
  end

  def example_pending(notification)
    write(notification.example, "skipped", notification.example.execution_result.pending_message)
  end

  def example_failed(notification)
    error = notification.example.execution_result.exception
    said = SpulReport.one_line(error.message)
    expected = error.is_a?(RSpec::Expectations::ExpectationNotMetError) if defined?(RSpec::Expectations)
    write(notification.example, "fail", expected ? said : "#{error.class}: #{said}")
  end

  private
    def write(example, outcome, reason = nil)
      name = SpulReport.one_line(example.full_description)
      name = example.location if name.empty?
      SpulReport.write("name" => name, "outcome" => outcome, "reason" => reason)
    end
end
