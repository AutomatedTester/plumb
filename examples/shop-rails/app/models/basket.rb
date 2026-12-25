class Basket < ApplicationRecord
  has_many :items, -> { order(:id) }, class_name: "BasketItem", dependent: :destroy
  has_one :order, dependent: :restrict_with_exception

  normalizes :discount_code, with: ->(code) { code.strip.upcase.presence }

  validate :discount_code_exists, if: :discount_code_changed?
  validate :discount_code_is_reached, if: :discount_code_changed?

  # Adds to what is there of the product already.
  def add(product, quantity)
    items.find_or_initialize_by(product:).tap do |item|
      item.quantity = item.quantity.to_i + quantity
      item.save
    end
  end

  def quote = Quote.new(subtotal_cents:, discount:)
  def subtotal_cents = items.includes(:product).sum(&:total_cents)
  def discount = discount_code && Discount.for(discount_code, subtotal_cents)

  # What the subtotal has to come to for the code, while it falls short.
  def discount_shortfall_cents = (Discount.minimum_for(discount_code) if discount_code && !discount)

  def quantity = items.sum(:quantity)

  private
    def discount_code_exists
      errors.add(:discount_code, :unknown) if discount_code && !Discount.exists?(code: discount_code)
    end

    def discount_code_is_reached
      return if errors.include?(:discount_code) || !discount_shortfall_cents

      errors.add(:discount_code, :not_reached, minimum: Pounds.format(discount_shortfall_cents))
    end
end
