"""Micro/macro benchmarks for the native engine (dump, load, validate, errors, nesting).

Run:  .venv/bin/python python_tests_native/bench_native.py
      MARSHMALLOW_NATIVE=0 .venv/bin/python python_tests_native/bench_native.py
"""

import datetime as dt
import os
import sys
import timeit
import uuid

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "performance"))
from benchmark import Author, Quote, QuoteSchema

from marshmallow import Schema, fields, validate


class Plain(Schema):
    id = fields.Int()
    first = fields.Str()
    last = fields.Str()
    book_count = fields.Float()
    age = fields.Float()
    address = fields.Str()


class Rich(Schema):
    id = fields.UUID(required=True)
    email = fields.Email()
    url = fields.URL()
    name = fields.Str(validate=validate.Length(min=1, max=50))
    age = fields.Int(validate=validate.Range(min=0, max=150))
    role = fields.Str(validate=validate.OneOf(["admin", "user"]))
    created = fields.DateTime()
    birthday = fields.Date()
    active = fields.Bool()
    tags = fields.List(fields.Str())
    meta = fields.Dict(keys=fields.Str(), values=fields.Int())
    ip = fields.IP()


def best(f, n):
    return min(timeit.repeat(f, number=n, repeat=5)) / n * 1e6


def main():
    a = Author(1, "Monty", "Python", 1000.0, 99.0, "London")
    q = Quote(1, a, "foo", dt.datetime(2019, 1, 1, 10, 0, 0), "book", 1.0, 2.0, 3.0)
    quotes = [q] * 100
    qs_many = QuoteSchema(many=True)
    quote_in = [
        {
            "author": {"first": "Monty", "last": "Python", "book_count": 1000, "age": 99, "address": "London"},
            "content": "foo",
            "book_name": "b",
            "page_number": 1,
            "line_number": 2,
            "col_number": 3,
        }
    ] * 100
    rich_in = {
        "id": str(uuid.UUID(int=12345)),
        "email": "monty@python.org",
        "url": "https://www.python.org/doc/",
        "name": "Monty",
        "age": 42,
        "role": "admin",
        "created": "2020-01-02T03:04:05.123456+01:00",
        "birthday": "1980-05-06",
        "active": "true",
        "tags": ["a", "b", "c"],
        "meta": {"x": 1, "y": 2},
        "ip": "192.168.0.1",
    }
    rich = Rich()
    rich_obj = rich.load(rich_in)
    bad_in = dict(rich_in, id="nope", email="x", url="y", age=-1, role="z", tags=[1], meta={"x": "q"})
    plain = Plain()
    pd = plain.dump(a)
    rows = [
        ("dump  QuoteSchema(many) per item (benchmark.py)", lambda: qs_many.dump(quotes), 200, 100),
        ("load  QuoteSchema(many) per item", lambda: qs_many.load(quote_in), 200, 100),
        ("dump  Plain (6 fields)", lambda: plain.dump(a), 20000, 1),
        ("load  Plain (6 fields)", lambda: plain.load(pd), 20000, 1),
        ("validate Plain (6 fields)", lambda: plain.validate(pd), 20000, 1),
        ("load  Rich (12 fields, validators)", lambda: rich.load(rich_in), 5000, 1),
        ("dump  Rich", lambda: rich.dump(rich_obj), 5000, 1),
        ("validate Rich invalid input (errors)", lambda: rich.validate(bad_in), 5000, 1),
    ]
    print("native:", os.environ.get("MARSHMALLOW_NATIVE", "1") != "0")
    for label, f, n, per in rows:
        print(f"{label:50s} {best(f, n) / per:8.3f} us")


if __name__ == "__main__":
    main()
