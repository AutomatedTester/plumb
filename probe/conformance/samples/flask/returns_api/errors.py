from flask import Flask
from marshmallow import ValidationError
from werkzeug.exceptions import HTTPException


def init_app(app: Flask) -> None:
    app.register_error_handler(ValidationError, invalid)
    app.register_error_handler(HTTPException, http_error)


def invalid(error: ValidationError) -> tuple[dict, int]:
    return {"error": "invalid", "message": "The request is not valid.", "fields": error.normalized_messages()}, 400


def http_error(error: HTTPException) -> tuple[dict, int]:
    return {"error": error.name, "message": error.description}, error.code or 500
