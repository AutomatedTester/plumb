class CheckoutsController < ApplicationController
  before_action :require_something_to_pay_for

  def show
    @checkout = Checkout.new(basket: current_basket, customer: Current.customer)
  end

  def create
    @checkout = Checkout.new(basket: current_basket, customer: Current.customer, **checkout_params)

    if order = @checkout.place
      forget_basket
      redirect_to order_path(order), notice: "Thank you. Your order is confirmed."
    else
      render :show, status: :unprocessable_entity
    end
  end

  private
    def require_something_to_pay_for
      if current_basket.order
        redirect_to order_path(current_basket.order)
      elsif current_basket.items.none?
        redirect_to basket_path
      end
    end

    def checkout_params = params.expect(checkout: %i[name address town postcode card_id agreed_total_cents])
end
