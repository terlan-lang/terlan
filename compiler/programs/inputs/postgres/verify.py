#!/usr/bin/python3 -I
"""Offline verifier fixture restricted to the four statements in Typed.terl."""
import json
import sys
from pathlib import Path


def main():
    if sys.argv[1:] != ["--analyze"]:
        sys.exit("expected --analyze")
    request = json.load(sys.stdin)
    schema = json.loads(Path(__file__).with_name("schema.json").read_text())
    if set(request) != {"sql", "parameters", "schema"} or schema != request["schema"]:
        sys.exit("unexpected verifier request")
    columns = {column["name"]: column for column in schema["relations"][0]["columns"]}
    plans = {
        "SELECT doc, note, active, title, id FROM checklist WHERE active = $1 ORDER BY id":
            (["Bool"], "many_rows", ["doc", "note", "active", "title", "id"]),
        "SELECT title, id FROM checklist WHERE id = $1 LIMIT 1":
            (["Int"], "optional_one", ["title", "id"]),
        "UPDATE checklist SET title = $1 WHERE id = $2":
            (["Binary", "Int"], "affected_rows", None),
        "SELECT id, title FROM checklist WHERE id = $1 FOR UPDATE":
            (["Int"], "many_rows", ["id", "title"]),
    }
    sql = request["sql"]
    params, count, fields = plans[sql]
    if params != request["parameters"]:
        sys.exit("incorrect parameter types or order")
    json.dump({
        "query_kind": "update" if fields is None else "select",
        "transaction_requirement": "active_transaction_required" if sql.endswith("FOR UPDATE") else "autocommit_allowed",
        "cardinality": count,
        "projection_fields": fields,
        "schema_projection": fields and [
            {"output_name": name, "source_column": columns[name]} for name in fields
        ],
    }, sys.stdout)


if __name__ == "__main__":
    main()
