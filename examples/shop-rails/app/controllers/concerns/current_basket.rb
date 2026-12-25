# The basket belongs to the browser, which keeps its id in a signed cookie.
module CurrentBasket
  extend ActiveSupport::Concern

  included do
    helper_method :current_basket
  end

  private
    # The browser's basket, or a new one that is saved once something is in it.
    def current_basket
      @current_basket ||= Basket.find_by(id: cookies.signed[:basket_id]) || Basket.new
    end

    # Whatever is added after paying goes in a basket of its own.
    def keep_basket
      @current_basket = Basket.new if current_basket.order
      current_basket.save!
      cookies.signed.permanent[:basket_id] = { value: current_basket.id, httponly: true, same_site: :lax }
    end

    def forget_basket
      cookies.delete(:basket_id)
    end
end
