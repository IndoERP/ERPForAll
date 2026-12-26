// SPDX-License-Identifier: MIT OR Apache-2.0
//! The steps of a signing request that several scenarios walk, as its sender and its recipients
//! take them.
use super::{ORIGINAL_PDF, Outside, REFUSED_PDF, caller, image, json, stage_pdf, upload_counts};
use erp_addon_base::attachments::Uploader;
use erp_addon_sign::recipient::{PublicAction, PublicReply, execute, issuer};
use erp_addon_sign::{FieldKind, Placement, RecipientInput};
use erp_orm::{BeginOptions, Context, Orm, Records, SUPERUSER_ID, UserId, jobs::JobRunner};
use erp_sdk::{Cell, ErrorKind, RawVals, Result, Transaction, Value as Cellular};
use erp_testkit::TestDb;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Office<'a> {
    pub db: &'a TestDb,
    pub orm: &'a Orm,
    pub outside: &'a Outside,
    pub runner: JobRunner,
    /// The company that signs. The sender also works in `home`, which comes first for them.
    pub company: i64,
    pub home: i64,
    pub sender: i64,
}

/// One row of the committed state.
macro_rules! row {
    ($office:expr, $sql:expr $(, $arg:expr)*) => {
        $office
            .db
            .client()
            .await
            .unwrap()
            .query_one($sql, &[$(&$arg),*])
            .await
            .unwrap()
    };
}

fn place(key: String, role: &str, kind: FieldKind, options: Vec<String>) -> Placement {
    Placement {
        key,
        role: role.to_owned(),
        page: 1,
        x: 0.1,
        y: 0.3,
        width: 0.23,
        height: 0.06,
        required: kind == FieldKind::Signature,
        kind,
        options,
    }
}

/// A signature and a text field for every recipient.
fn fields(people: usize) -> Vec<Placement> {
    (0..people)
        .flat_map(|index| {
            let role = format!("signer{index}");
            [
                place(
                    format!("signature{index}"),
                    &role,
                    FieldKind::Signature,
                    vec![],
                ),
                place(format!("text{index}"), &role, FieldKind::Text, vec![]),
            ]
        })
        .collect()
}

impl Office<'_> {
    pub async fn begin(&self, user: i64, companies: &[i64]) -> Transaction {
        let options = BeginOptions::caller(UserId::new(user).unwrap())
            .unwrap()
            .context(Context::from_pairs([(
                "allowed_company_ids",
                Cellular::list(companies.iter().copied().map(Cellular::Int)),
            )]));
        self.orm.begin_opts(options).await.unwrap()
    }

    fn request(tx: &Transaction, id: i64) -> Records {
        let requests = tx.env().records("sign.request").unwrap();
        requests.browse([id]).unwrap()
    }

    /// A draft in the signing company with one PDF. The recipients sign one after the other.
    pub async fn draft(&self, name: &str, people: &[&str]) -> i64 {
        let upload = stage_pdf(self.orm, self.company, self.sender, ORIGINAL_PDF).await;
        let mut tx = self.begin(self.sender, &[self.company]).await;
        let draft = tx
            .env()
            .records("sign.request")
            .unwrap()
            .create(
                &mut tx,
                vec![RawVals::new().set_cell("name", Cell::Str(name.into()))],
            )
            .await
            .unwrap();
        let _: i64 = draft
            .call(&mut tx, "erp_add_document", (format!("{name}.pdf"), upload))
            .await
            .unwrap();
        let id = draft.int().unwrap();
        tx.commit().await.unwrap();
        drop(tx);
        Uploader::flush_outcomes().await;
        self.prepare(id, people).await;
        id
    }

    /// Place the fields on the first PDF of a draft and name its recipients.
    pub async fn prepare(&self, request: i64, people: &[&str]) {
        let document: i64 = row!(
            self,
            "SELECT min(id)::bigint FROM sign_document WHERE request_id=$1",
            request
        )
        .get(0);
        let mut tx = self.begin(self.sender, &[self.company]).await;
        let draft = Self::request(&tx, request);
        let _: () = draft
            .call(&mut tx, "erp_set_fields", (document, fields(people.len())))
            .await
            .unwrap();
        let recipients: Vec<RecipientInput> = (0i32..)
            .zip(people)
            .map(|(index, address)| RecipientInput {
                name: format!("Recipient {index}"),
                email: (*address).to_owned(),
                role: format!("signer{index}"),
                sequence: index + 1,
            })
            .collect();
        let _: () = draft
            .call(&mut tx, "erp_set_recipients", (recipients,))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// Press a button of the request form.
    pub async fn press(
        &self,
        user: i64,
        companies: &[i64],
        request: i64,
        button: &'static str,
    ) -> Result<()> {
        let mut tx = self.begin(user, companies).await;
        let done: Result<()> = Self::request(&tx, request).call(&mut tx, button, ()).await;
        match done {
            Ok(()) => tx.commit().await,
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// Run every job that is due, and those that these jobs queue.
    pub async fn run_jobs(&self) {
        while self.runner.tick().await.unwrap().claimed > 0 {}
    }

    /// The public page: it runs as the person the request belongs to, as the served one does.
    pub async fn portal(&self, token: &str, action: PublicAction) -> Result<PublicReply> {
        let mut lookup = self.orm.begin(SUPERUSER_ID).await?;
        let owner = Box::pin(issuer(&mut lookup, token, &action)).await;
        lookup.rollback().await?;
        drop(lookup);
        let (sender, company) = owner?;
        let mut tx = self.orm.begin_opts(caller(sender, company)).await?;
        let reply = Box::pin(execute(&mut tx, token, action)).await;
        match reply {
            Ok(reply) => tx.commit().await.map(|()| reply),
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// The secret of the newest link that was mailed to `address`.
    pub fn link(&self, address: &str) -> String {
        let mails = self.outside.mailbox.lock().unwrap();
        mails
            .iter()
            .rev()
            .filter(|mail| mail.recipient == address)
            .find_map(|mail| mail.body.rsplit_once('#'))
            .unwrap_or_else(|| panic!("no invitation for {address}"))
            .1
            .trim()
            .to_owned()
    }

    /// What was mailed to `address`, oldest first.
    pub fn subjects(&self, address: &str) -> Vec<String> {
        let mails = self.outside.mailbox.lock().unwrap();
        mails
            .iter()
            .filter(|mail| mail.recipient == address)
            .map(|mail| mail.subject.clone())
            .collect()
    }

    /// Open the newest link that was mailed to `address` and verify it with the mailed code.
    pub async fn open(&self, address: &str) -> String {
        let link = self.link(address);
        let asked = json(self.portal(&link, PublicAction::RequestCode).await.unwrap());
        assert_eq!(asked["status"], "code_requested");
        self.run_jobs().await;
        let code = self
            .outside
            .mailbox
            .lock()
            .unwrap()
            .iter()
            .rfind(|mail| mail.recipient == address)
            .unwrap()
            .body
            .split_ascii_whitespace()
            .map(|word| word.trim_end_matches('.'))
            .find(|word| word.len() == 6 && word.bytes().all(|byte| byte.is_ascii_digit()))
            .unwrap()
            .to_owned();
        let verified = json(
            self.portal(&link, PublicAction::VerifyCode { code })
                .await
                .unwrap(),
        );
        verified["session"].as_str().unwrap().to_owned()
    }

    /// Submit the signature and the text of the recipient at `index`.
    pub async fn submit(&self, session: &str, index: usize, text: &str) -> Value {
        let values = BTreeMap::from([
            (format!("signature{index}"), image()),
            (format!("text{index}"), text.to_owned()),
        ]);
        let submit = PublicAction::Submit {
            consent: true,
            values,
        };
        json(self.portal(session, submit).await.unwrap())["status"].clone()
    }

    pub async fn state(&self, request: i64) -> (String, Option<String>) {
        let row = row!(
            self,
            "SELECT state,seal_error FROM sign_request WHERE id=$1",
            request
        );
        (row.get(0), row.get(1))
    }

    /// The states of the recipients in signing order.
    pub async fn recipients(&self, request: i64) -> Vec<String> {
        row!(
            self,
            "SELECT array_agg(state::text ORDER BY sequence) FROM sign_recipient WHERE request_id=$1",
            request
        )
        .get(0)
    }
}

/// A request of the second selected company is mailed for that company.
pub(super) async fn mail_leaves_for_the_second_company(office: &Office<'_>) {
    let address = "siti@example.invalid";
    let request = office.draft("Second company", &[address]).await;
    for button in ["action_send", "action_remind"] {
        office
            .press(
                office.sender,
                &[office.home, office.company],
                request,
                button,
            )
            .await
            .unwrap();
        office.run_jobs().await;
    }
    assert_eq!(
        office.subjects(address),
        [
            "Document awaiting your signature",
            "Document awaiting your signature"
        ]
    );
    let row = row!(
        office,
        "SELECT (SELECT count(*) FROM sign_evidence WHERE request_id=$1 AND name='email_accepted'),
                (SELECT count(*) FROM erp_job WHERE state='dead')",
        request
    );
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (2, 0));
    // The expiry waits for the same company, whichever one the sender uses first later on.
    let expiry = row!(
        office,
        "SELECT run_as_company FROM erp_job
         WHERE kind='sign.expire' AND (payload->>'request')::bigint=$1",
        request
    );
    assert_eq!(expiry.get::<_, i64>(0), office.company);
}

/// What the signing worker refuses is refused while somebody can still correct it.
pub(super) async fn refusals_come_before_the_last_signature(office: &Office<'_>) {
    let upload = stage_pdf(office.orm, office.company, office.sender, REFUSED_PDF).await;
    let mut tx = office.begin(office.sender, &[office.company]).await;
    let before = upload_counts(&mut tx).await;
    let requests = tx.env().records("sign.request").unwrap();
    let error = requests
        .call::<(String, String), Cellular>(
            &mut tx,
            "erp_create_from_upload",
            ("Price list.pdf".to_owned(), upload),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Validation);
    assert_eq!(error.to_string(), "Price list.pdf: This PDF has comments.");
    assert_eq!(upload_counts(&mut tx).await, before);
    tx.rollback().await.unwrap();
    drop(tx);

    let request = office
        .draft("Delivery terms", &["budi@example.invalid"])
        .await;
    let document: i64 = row!(
        office,
        "SELECT id::bigint FROM sign_document WHERE request_id=$1",
        request
    )
    .get(0);
    let mut placed = fields(1);
    let long = "a".repeat(80);
    let options = vec!["Yes".to_owned(), long.clone()];
    placed.push(place(
        "choice".into(),
        "signer0",
        FieldKind::Selection,
        options,
    ));
    let mut tx = office.begin(office.sender, &[office.company]).await;
    let _: () = Office::request(&tx, request)
        .call(&mut tx, "erp_set_fields", (document, placed))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    drop(tx);
    let refused = office
        .press(office.sender, &[office.company], request, "action_send")
        .await
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Delivery terms.pdf: The text of a field does not fit."
    );
    assert_eq!(office.state(request).await.0, "draft");
    assert_eq!(office.recipients(request).await, ["pending"]);

    office.prepare(request, &["budi@example.invalid"]).await;
    office
        .press(office.sender, &[office.company], request, "action_send")
        .await
        .unwrap();
    office.run_jobs().await;
    let session = office.open("budi@example.invalid").await;
    assert_eq!(office.submit(&session, 0, &long).await, "value_refused");
    assert_eq!(office.state(request).await.0, "sent");
    assert_eq!(office.recipients(request).await, ["invited"]);
    assert_eq!(office.submit(&session, 0, "Jl. Merdeka 1").await, "signed");
    office.run_jobs().await;
    assert_eq!(office.state(request).await, ("completed".into(), None));
}
