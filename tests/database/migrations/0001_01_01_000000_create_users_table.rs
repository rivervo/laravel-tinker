use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name");
            table.string("email");
            table.integer("votes").default(0);
            table.boolean("active").default(true);
            table.timestamp("created_at").nullable();
        })
        .await
}
