//! Fixture addon `test_wasm_life`: defines its own model and one method, and is compiled to a
//! component that `erp-modules` installs into a running database from a `.erpaddon` package.
//! Only the field kinds and attributes the runtime install
//! reads from `describe()` are used.

use erp_sdk::prelude::*;

erp_sdk::addon!(name = "test_wasm_life", depends = ["base"]);

// the leaf crate exports the component; natively this expands to nothing
erp_sdk::export_component!();

/// The text this addon adds, so a test can read it in a result.
pub const MARK: &str = "life";

/// `test.wasm.life`.
#[model(name = "test.wasm.life", description = "WASM lifecycle fixture")]
pub struct Life {
    /// Title.
    #[field(char, required = true)]
    pub name: Option<Arc<str>>,
    /// Quantity.
    #[field(integer)]
    pub qty: i32,
    /// Nonstored ordinary compute used to test package-only input/output admission.
    #[field(integer, compute = "_compute_copy", compute_sudo = false)]
    pub copied_qty: i32,
    /// Arbitrary structured business payload.
    #[field(json)]
    pub payload: Option<erp_sdk::serde_json::Value>,
    /// A date period with explicit field bounds.
    #[field(date_range, bounds = "[)")]
    pub dates: Option<DateRange>,
    /// A timestamp period retaining microseconds.
    #[field(datetime_range, bounds = "[]")]
    pub times: Option<DatetimeRange>,
    /// Children reached through the inverse relation.
    #[field(one2many, comodel = "test.wasm.life.child", inverse_name = "parent_id")]
    pub child_ids: X2many<LifeChild>,
    /// Independently linked records.
    #[field(many2many, comodel = "test.wasm.life.child")]
    pub tag_ids: X2many<LifeChild>,
}

/// A child defined by the component, not linked into the host.
#[model(name = "test.wasm.life.child", description = "WASM child")]
pub struct LifeChild {
    #[field(char)]
    pub name: Option<Arc<str>>,
    #[field(many2one, comodel = "test.wasm.life", ondelete = "cascade")]
    pub parent_id: Many2one<Life>,
}

#[methods(Life)]
impl Life {
    /// Copies the declared ordinary input; there is no native stub in host inventory.
    #[compute(depends = ["qty"])]
    fn _compute_copy(batch: &mut Batch<'_, Life>) -> Result<()> {
        for i in batch.indices() {
            let qty = batch.get(i, Self::QTY)?;
            batch.set(i, Self::COPIED_QTY, qty)?;
        }
        Ok(())
    }

    /// Execute real guest CRUD, typed relations and business-field codecs.
    #[method(wire)]
    async fn exercise_business_fields(
        this: &RecordSet<Life>,
        tx: &mut Transaction,
    ) -> Result<erp_sdk::serde_json::Value> {
        let row = this.ensure_one()?;
        let payload = erp_sdk::serde_json::json!({"nested": [false, null, 9007199254740993_i64]});
        let dates = DateRange::new(Some(Date::from_days(-5)), None);
        let times = DatetimeRange::new(None, Some(DateTime::from_micros(1709164800123456)));
        row.write(
            tx,
            row.vals()
                .set(Self::PAYLOAD, Some(payload))
                .set(Self::DATES, dates)
                .set(Self::TIMES, times),
        )
        .await?;
        let children = row.env().model::<LifeChild>()?;
        let made = children
            .create(tx, vec![children.vals().set(LifeChild::NAME, "child")])
            .await?;
        let id = made.rec_ids()[0];
        row.write(
            tx,
            row.vals()
                .commands(Self::CHILD_IDS, [Cmd::link(id)])
                .commands(Self::TAG_IDS, [Cmd::link(id)]),
        )
        .await?;
        let linked = row.related(tx, Self::TAG_IDS).await?.rec_ids().len();

        // Exercise all five ABI1 relation commands. In particular, unlink
        // a many2many relation without deleting its target, then explicitly
        // delete a separately created target through the relation.
        let other = children
            .create(tx, vec![children.vals().set(LifeChild::NAME, "other")])
            .await?;
        let other_id = other.rec_ids()[0];
        row.write(
            tx,
            row.vals()
                .commands(Self::TAG_IDS, [Cmd::set([id, other_id])]),
        )
        .await?;
        let set_count = row.related(tx, Self::TAG_IDS).await?.rec_ids().len();
        row.write(tx, row.vals().commands(Self::TAG_IDS, [Cmd::unlink(id)]))
            .await?;
        let unlinked_count = row.related(tx, Self::TAG_IDS).await?.rec_ids().len();
        let retained_child = row.related(tx, Self::CHILD_IDS).await?.rec_ids().len();
        row.write(
            tx,
            row.vals().commands(Self::TAG_IDS, [Cmd::delete(other_id)]),
        )
        .await?;
        let deleted_count = row.related(tx, Self::TAG_IDS).await?.rec_ids().len();
        row.write(tx, row.vals().commands(Self::TAG_IDS, [Cmd::link(id)]))
            .await?;
        row.write(tx, row.vals().commands(Self::TAG_IDS, [Cmd::clear()]))
            .await?;
        let dates = row.get(tx, Self::DATES).await?;
        let times = row.get(tx, Self::TIMES).await?;
        Ok(erp_sdk::serde_json::json!({
            "payload": row.get(tx, Self::PAYLOAD).await?,
            "date_lower": dates.and_then(|range| range.lower()).map(|day| day.days()),
            "date_upper": dates.and_then(|range| range.upper()).map(|day| day.days()),
            "time_upper": times.and_then(|range| range.upper()).map(|time| time.micros()),
            "linked": linked,
            "set_count": set_count,
            "unlinked_count": unlinked_count,
            "retained_child": retained_child,
            "deleted_count": deleted_count,
            "deleted_id": other_id.get(),
            "tags": row.related(tx, Self::TAG_IDS).await?.rec_ids().len(),
            "children": row.related(tx, Self::CHILD_IDS).await?.rec_ids().len(),
        }))
    }

    /// Upper-cases the text and appends the mark.
    #[method(wire)]
    async fn shout(this: &RecordSet<Life>, tx: &mut Transaction, text: String) -> Result<String> {
        let _ = (this, tx);
        Ok(format!("{}{MARK}", text.to_uppercase()))
    }
}
