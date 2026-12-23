//! PostgreSQL, MySQL, Redis, MongoDB and mail nodes. Node-RED has no such core nodes: their contract
//! is `docs/architecture/databases.md` (D41).

#[cfg_attr(
    not(all(feature = "mail", feature = "mongodb", feature = "mysql", feature = "postgres", feature = "redis")),
    allow(dead_code)
)]
mod common;
#[cfg(feature = "mail")]
mod mail;
#[cfg(feature = "mongodb")]
mod mongo;
#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "redis")]
mod redis;
