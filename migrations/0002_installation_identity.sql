CREATE TABLE installation (
    id integer PRIMARY KEY CHECK (id=1),
    chain_identity text NOT NULL,
    key_id bytea NOT NULL
);
