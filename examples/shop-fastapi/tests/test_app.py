from fastapi.testclient import TestClient


def test_every_address_that_is_not_the_api_is_the_pages(client: TestClient) -> None:
    for address in ("/", "/products/enamel-mug", "/orders/1001", "/no/such/page"):
        response = client.get(address, headers={"Accept": "text/html"})
        assert response.status_code == 200
        assert "The pages" in response.text


def test_their_files_are_served_and_a_missing_one_is_not_a_page(client: TestClient) -> None:
    assert "javascript" in client.get("/assets/app.js").headers["Content-Type"]
    assert client.get("/assets/old.js").status_code == 404


def test_the_api_answers_in_json_when_there_is_nothing(client: TestClient) -> None:
    for response in (client.get("/api/teapots"), client.post("/api/teapots"), client.get("/api")):
        assert (response.status_code, response.json()) == (404, {"error": "not_found"})


def test_a_body_that_is_not_json_is_refused(client: TestClient) -> None:
    response = client.post("/api/carts/1/items", content="{", headers={"Content-Type": "application/json"})
    assert (response.status_code, response.json()) == (400, {"error": "bad_json"})


def test_it_is_healthy(client: TestClient) -> None:
    assert client.get("/healthz").json() == {"ok": True}
