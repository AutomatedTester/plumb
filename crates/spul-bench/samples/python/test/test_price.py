from price import price


def test_a_few_cost_their_full_price():
    assert price(2, 1440) == 2880


def test_ten_or_more_are_a_tenth_off():
    assert price(10, 1440) == 12960
