# Integration Guide

How to keep denormalized documents up to date when the tables they come from change. The examples on this page build on
each other.

## The example

A blog has users and posts. A feed is stored as one document, with everything needed to show it:

```sql
CREATE TABLE tb_user (id integer PRIMARY KEY, name text NOT NULL);
CREATE TABLE tb_post (
    id integer PRIMARY KEY,
    user_id integer NOT NULL REFERENCES tb_user,
    title text NOT NULL,
    created_at date NOT NULL
);
CREATE TABLE tv_feed (id integer PRIMARY KEY, data jsonb NOT NULL);

INSERT INTO tb_user VALUES (1, 'Alice'), (2, 'Bob');
INSERT INTO tb_post VALUES (10, 1, 'First', '2026-01-10'), (11, 2, 'Second', '2026-01-11');

INSERT INTO tv_feed VALUES (1, '{
    "stats": {"posts": 2},
    "posts": [
        {"id": 11, "title": "Second", "created_at": "2026-01-11", "author": {"id": 2, "name": "Bob"}},
        {"id": 10, "title": "First", "created_at": "2026-01-10", "author": {"id": 1, "name": "Alice"}}
    ]
}');
```

## Changing an element

Native SQL aggregates the array again to change one title:

```sql
UPDATE tv_feed
SET data = jsonb_set(data, '{posts}', (
    SELECT jsonb_agg(CASE WHEN post->'id' = '10' THEN post || '{"title": "Hello"}' ELSE post END ORDER BY position)
    FROM jsonb_array_elements(data->'posts') WITH ORDINALITY AS t(post, position)
))
WHERE id = 1;
```

With `jsonb_delta`:

```sql
UPDATE tv_feed
SET data = jsonb_array_update_where(data, 'posts', 'id', '10', '{"title": "Hello, world"}')
WHERE id = 1;

SELECT data->'posts'->1 FROM tv_feed;
-- Result: {"id": 10, "title": "Hello, world", "created_at": "2026-01-10", "author": {"id": 1, "name": "Alice"}}
```

The merge is shallow: an `author` in the last argument would replace the whole `author` of the post. To change a field
inside it, give its path:

```sql
UPDATE tv_feed
SET data = jsonb_delta_array_update_where_path(data, 'posts', 'id', '11', 'author.name', '"Robert"')
WHERE id = 1;

SELECT data->'posts'->0->'author' FROM tv_feed;
-- Result: {"id": 2, "name": "Robert"}
```

## Several changes to one document

A new post changes the array and the count. One changeset makes both changes in one `UPDATE`:

```sql
UPDATE tv_feed
SET data = jsonb_apply_changeset(data, '[
    {"op": "array_upsert", "path": "posts", "match_key": "id", "match_value": 12,
     "value": {"id": 12, "title": "Third", "created_at": "2026-01-12", "author": {"id": 1, "name": "Alice"}},
     "sort_key": "created_at", "sort_order": "DESC"},
    {"op": "increment", "path": "stats.posts", "by": 1}
]')
WHERE id = 1;

SELECT data->'stats', data->'posts'->0->'title' FROM tv_feed;
-- Result: {"posts": 3}|"Third"
```

Two calls would be about as fast here: see [Changesets](PERFORMANCE.md#changesets). `array_upsert` can be repeated
safely, for example when an event is delivered twice; `increment` cannot.

## Finding the rows to change

An `UPDATE` writes a new version of each row it selects, even if the document does not change. So select only the
documents that contain the element.

`jsonb_array_contains_id` tests one document, but PostgreSQL has to read all of them to call it. In a large table, use
the operator `@>` with a GIN index:

```sql
CREATE INDEX tv_feed_posts ON tv_feed USING gin ((data->'posts') jsonb_path_ops);

UPDATE tv_feed
SET data = jsonb_array_update_where(data, 'posts', 'id', '12', '{"title": "Third post"}')
WHERE data->'posts' @> '[{"id": 12}]';
```

The index makes each change of a document slower. If the relation is also in a table, as `tb_post.user_id` is here, an
ordinary index there may be all you need.

## Triggers

This trigger keeps the feeds up to date with the posts:

```sql
CREATE FUNCTION tb_post_to_feed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        UPDATE tv_feed
        SET data = jsonb_apply_changeset(data, jsonb_build_array(
            jsonb_build_object('op', 'array_delete', 'path', 'posts', 'match_key', 'id', 'match_value', OLD.id),
            '{"op": "increment", "path": "stats.posts", "by": -1}'::jsonb
        ))
        WHERE data->'posts' @> jsonb_build_array(jsonb_build_object('id', OLD.id));
    ELSE
        UPDATE tv_feed
        SET data = jsonb_array_update_where(
            data, 'posts', 'id', to_jsonb(NEW.id), jsonb_build_object('title', NEW.title)
        )
        WHERE data->'posts' @> jsonb_build_array(jsonb_build_object('id', NEW.id));
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER tb_post_to_feed AFTER UPDATE OF title OR DELETE ON tb_post
FOR EACH ROW EXECUTE FUNCTION tb_post_to_feed();

UPDATE tb_post SET title = 'Edited' WHERE id = 10;
DELETE FROM tb_post WHERE id = 11;

SELECT data->'stats'->'posts', jsonb_path_query_array(data, '$.posts[*].title') FROM tv_feed;
-- Result: 2|["Third post", "Edited"]
```

If one statement changes many posts, this updates the same feed once for each of them. A trigger
`FOR EACH STATEMENT` with a transition table can collect the changes into one changeset for each feed.

[pg_tviews](https://github.com/fraiseql/pg_tviews) maintains such tables without triggers of your own.

## Concurrent changes

Compute the new document in the `UPDATE` that stores it, from the column itself, as all examples here do. If two
transactions change the same row at the default isolation level, the second waits, then works on the document that the
first has stored.

A document that was read earlier, by the application or in a subquery, can be out of date by the time it is written, and
the other transaction's change is lost. This also applies to
[jsonb_array_update_multi_row](api-reference.md#jsonb_array_update_multi_row), which takes documents and not rows.
