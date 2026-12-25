require "test_helper"

class ReceiptJobTest < ActiveJob::TestCase
  include ActionMailer::TestHelper

  # A mail provider that is down for as many deliveries as it is told to be.
  class FlakyDelivery
    cattr_accessor :failures, default: 0
    def initialize(settings) = nil

    def deliver!(mail)
      raise Net::ReadTimeout if (self.failures -= 1) >= 0

      ActionMailer::Base.deliveries << mail
    end
  end

  setup do
    travel_to Time.utc(2026, 1, 1, 9)
    @order = checkout_for(baskets(:sams)).place
    clear_enqueued_jobs
  end

  test "sends the receipt once" do
    assert_emails 1 do
      2.times { ReceiptJob.perform_now(@order) }
    end
    assert_equal Time.current, @order.reload.receipt_sent_at
  end

  test "tries again ten minutes later when the mail provider fails" do
    with_failing_deliveries(1) do
      assert_enqueued_with(job: ReceiptJob, args: [ @order ], at: 10.minutes.from_now) do
        ReceiptJob.perform_now(@order)
      end
      assert_not_predicate @order.reload, :receipt_sent?

      travel 10.minutes
      assert_emails(1) { perform_enqueued_jobs }
      assert_equal Time.current, @order.reload.receipt_sent_at
    end
  end

  private
    def with_failing_deliveries(count)
      FlakyDelivery.failures = count
      ActionMailer::Base.add_delivery_method :flaky, FlakyDelivery
      OrderMailer.delivery_method = :flaky
      yield
    ensure
      OrderMailer.delivery_method = :test
    end
end
