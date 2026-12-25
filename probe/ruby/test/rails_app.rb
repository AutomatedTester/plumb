# frozen_string_literal: true

# A Rails application with a job on Solid Queue, in the database at
# DATABASE_URL. `ruby rails_app.rb web` makes the tables, then does what it
# reads, line by line; `ruby rails_app.rb jobs` is its bin/jobs.

$stdout.sync = true
require "rails"
require "active_record/railtie"
require "active_job/railtie"
require "solid_queue"
require "tmpdir"

class App < Rails::Application
  config.load_defaults 8.1
  config.root = Dir.mktmpdir
  config.eager_load = false
  config.logger = Logger.new(File::NULL)
  config.active_job.queue_adapter = :solid_queue
  config.solid_queue.supervisor_pidfile = nil
end
App.initialize!

class ReceiptJob < ActiveJob::Base
  class ProviderDown < StandardError; end

  retry_on ProviderDown, wait: 10.minutes, attempts: 2

  def perform(fails: false)
    raise ProviderDown, "the provider is down" if fails && executions == 1

    ActiveRecord::Base.connection.select_value("SELECT 'sent'")
  end
end

case ARGV.first
when "web"
  ActiveRecord::Schema.verbose = false
  load "#{Gem.loaded_specs["solid_queue"].full_gem_path}/lib/generators/solid_queue/install/templates/db/queue_schema.rb"
  puts "ready"
  while (line = $stdin.gets)
    eval(line)
    puts "did it"
  end
when "jobs"
  SolidQueue::Supervisor.start(mode: ENV.fetch("MODE", "fork"), skip_recurring: true)
end
