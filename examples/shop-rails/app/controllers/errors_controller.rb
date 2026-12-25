# Stands in for public/404.html and public/500.html, so that a page that is
# not there still looks like the shop.
class ErrorsController < ApplicationController
  skip_forgery_protection

  def not_found
    render status: :not_found, formats: :html
  end

  # Whatever went wrong may go wrong again, so this page needs nothing.
  skip_before_action :set_current_customer, only: :internal_server_error

  def internal_server_error
    render file: Rails.public_path.join("500.html"), layout: false, status: :internal_server_error
  end
end
