-------------------------- MODULE AttachmentCleanup --------------------------
\* SPDX-License-Identifier: MIT OR Apache-2.0
\* Can an attachment that was saved lose its file?
\*
\* ERPForAll keeps one copy of a file, whoever attaches it: one `ir_blob` row and one object in the store per SHA-256. When the last
\* attachment is gone, background jobs remove the row and the object. Any node may attach the file at that same moment, any
\* connection may break, and the store takes no part in the database transaction. TLC tries every order of these steps for one file;
\* check.sh runs it.
\*
\* Each action below is one SQL statement or one store call of the code and names the function it stands for. Reading a snapshot
\* and locking rows are separate, because other nodes act in between. Writes and the commit after them are one action where nobody
\* can notice what lies between: the writes are not visible yet, and whoever needs the row waits for its lock or passes over it.
\* A store call is never joined with anything. Files: addons/base/src/attachments/{link,gc,upload,cleanup}.rs,
\* crates/erp-blob/src/{object,local}.rs.

EXTENDS TLC

CONSTANTS
  Linkers,               \* transactions that attach this file at the same time; each may attach again and again
  DeleteOutlivesSweep,   \* TRUE: a delete request can still reach the store after the transaction that sent it has ended
  Broken                 \* "nothing", or the one protection that is taken away to see that the check notices

VARIABLES
  row,        \* the committed ir_blob row: state "none", "live" or "deleting"; old: past the grace; swept: sweep_attempted_at is set
  attached,   \* the linkers whose committed ir_attachment row points to the file
  queued,     \* ir_blob_gc_candidate names the file
  object,     \* the store has the object
  staged,     \* per linker: the store has the staging object of its upload
  upload,     \* per linker: its ir_blob_upload row: "ready", "expired", "failed", "consumed" or "gone"
  source,     \* per linker: "upload" (Source::Upload), "stream" (Source::Staged) or "copy" (Source::Blob)
  step,       \* per linker: how far its transaction is
  saw,        \* per linker: the row's state when the linker locked it; "none": it inserted the row
  job,        \* how far the running maintenance transaction is; ownership::lock allows one at a time in the whole cluster
  seen,       \* whether the snapshot of the job's current statement shows an attachment
  picked,     \* sweep_mark has committed and gave the file to sweep_remove
  cleaned,    \* the linker whose upload the staging cleaner works on
  deletes     \* delete requests the store has not carried out: "awaited" by a sweep, "stray" once that sweep has ended

vars == <<row, attached, queued, object, staged, upload, source, step, saw, job, seen, picked, cleaned, deletes>>
linker == <<source, step, saw>>
files == <<staged, upload>>
sweep == <<job, seen, picked, cleaned>>

NoRow == [state |-> "none", old |-> FALSE, swept |-> FALSE]
Live == [state |-> "live", old |-> FALSE, swept |-> FALSE]
Nobody == "nobody"

Init ==
  /\ row = NoRow /\ attached = {} /\ queued = FALSE /\ object = FALSE
  /\ staged = [l \in Linkers |-> TRUE] /\ upload = [l \in Linkers |-> "ready"]
  /\ source = [l \in Linkers |-> "upload"] /\ step = [l \in Linkers |-> "idle"] /\ saw = [l \in Linkers |-> "none"]
  /\ job = "none" /\ seen = FALSE /\ picked = FALSE /\ cleaned = Nobody /\ deletes = {}

------------------------------------------------------------------------------
\* Locks

Working(l) == step[l] \in {"row locked", "bytes proved", "row revived"}

\* ir_blob_upload.state = 1: the only rows that mark_upload_state of upload.rs changes. It waits for the cleaner's FOR UPDATE and
\* then finds the row gone.
Open(l) == upload[l] \in {"ready", "expired"} /\ cleaned # l

\* FOR KEY SHARE of link.rs, held until the transaction ends. The jobs' FOR UPDATE SKIP LOCKED passes over such a row.
SharedByLinker == Broken # "linker takes no row lock" /\ \E l \in Linkers : Working(l) /\ saw[l] # "none"

\* An uncommitted ir_blob row: another INSERT of the same digest waits for it.
InsertPending == \E l \in Linkers : Working(l) /\ saw[l] = "none"

\* FOR UPDATE of sweep_remove, held until its transaction ends: a linker's FOR KEY SHARE waits for it.
LockedBySweep == job \in {"row removed", "delete sent", "object deleted"}

------------------------------------------------------------------------------
\* Attaching the file: link.rs, inside the business transaction. Any step may be the last one: see LinkerEnds.

\* Uploader::stage has stored the bytes and committed its row; link consumes that row, which locks it, or copies an attachment.
LinkerStarts(l) ==
  /\ step[l] = "idle"
  /\ \E from \in {"upload", "stream", "copy"} :
       /\ IF from = "copy" THEN attached # {} ELSE upload[l] = "ready"
       /\ source' = [source EXCEPT ![l] = from]
  /\ step' = [step EXCEPT ![l] = "started"]
  /\ UNCHANGED <<row, attached, queued, object, files, saw, sweep, deletes>>

\* link.rs step 2, SELECT .. FOR KEY SHARE, and step 3, INSERT .. ON CONFLICT DO NOTHING, when there is no row.
LinkerLocksRow(l) ==
  /\ step[l] = "started" /\ ~LockedBySweep
  /\ row.state = "none" => source[l] # "copy" /\ ~InsertPending
  /\ saw' = [saw EXCEPT ![l] = row.state]
  /\ step' = [step EXCEPT ![l] = "row locked"]
  /\ UNCHANGED <<row, attached, queued, object, files, source, sweep, deletes>>

\* link.rs step 4. A live row is trusted. Otherwise promote (create-only; an object that is there is accepted) or, without bytes of
\* its own, prove_present. When neither works the transaction fails: only LinkerEnds is left.
LinkerProvesBytes(l) ==
  /\ step[l] = "row locked"
  /\ \/ saw[l] = "live" /\ UNCHANGED object
     \/ saw[l] # "live" /\ source[l] # "copy" /\ (object \/ staged[l]) /\ object' = TRUE
     \/ saw[l] # "live" /\ source[l] = "copy" /\ (object \/ Broken = "revive without proof") /\ UNCHANGED object
  /\ step' = [step EXCEPT ![l] = "bytes proved"]
  /\ UNCHANGED <<row, attached, queued, files, source, saw, sweep, deletes>>

\* link.rs step 4, SELECT .. FOR NO KEY UPDATE and UPDATE ir_blob SET state = 0: waits for another linker that does the same.
LinkerRevives(l) ==
  /\ step[l] = "bytes proved" /\ saw[l] = "deleting"
  /\ row.state # "none" /\ ~LockedBySweep
  /\ \A other \in Linkers : step[other] # "row revived"
  /\ step' = [step EXCEPT ![l] = "row revived"]
  /\ UNCHANGED <<row, attached, queued, object, files, source, saw, sweep, deletes>>

\* The business transaction commits: the attachment, the row and, for an upload, its state 2. For a stream, after_commit writes
\* state 2 later; it writes 3 when the reply to COMMIT was lost, and nothing when the node stops or the upload row is gone.
LinkerCommits(l) ==
  /\ \/ step[l] = "row revived"
     \/ step[l] = "bytes proved" /\ saw[l] = "none"
     \/ step[l] = "bytes proved" /\ saw[l] = "live" /\ row.state # "none" /\ ~LockedBySweep  \* the foreign key of blob_id
  /\ attached' = attached \cup {l}
  /\ row' = IF saw[l] = "live" THEN row ELSE Live
  /\ step' = [step EXCEPT ![l] = "attached"]
  /\ \/ source[l] = "upload" /\ upload' = [upload EXCEPT ![l] = "consumed"]
     \/ source[l] = "stream" /\ Open(l) /\ \E after \in {"consumed", "failed"} : upload' = [upload EXCEPT ![l] = after]
     \/ source[l] # "upload" /\ UNCHANGED upload
  /\ UNCHANGED <<queued, object, staged, source, saw, sweep, deletes>>

\* An error, a serialization failure or a lost connection: everything but the object is undone. The unit of work may start again.
LinkerEnds(l) ==
  /\ step[l] = "started" \/ Working(l)
  /\ step' = [step EXCEPT ![l] = "idle"]
  /\ \/ UNCHANGED upload
     \/ source[l] = "stream" /\ Open(l) /\ upload' = [upload EXCEPT ![l] = "failed"]  \* UploadOutcomeGuard
  /\ UNCHANGED <<row, attached, queued, object, staged, source, saw, sweep, deletes>>

\* A user removes the attachment; the trigger ir_attachment_gc_delete names the blob for collection in the same transaction.
AttachmentRemoved(l) ==
  /\ l \in attached
  /\ attached' = attached \ {l} /\ queued' = TRUE
  /\ step' = [step EXCEPT ![l] = "idle"]
  /\ UNCHANGED <<row, object, files, source, saw, sweep, deletes>>

UploadExpires(l) ==
  /\ upload[l] = "ready" /\ upload' = [upload EXCEPT ![l] = "expired"]
  /\ UNCHANGED <<row, attached, queued, object, staged, linker, sweep, deletes>>

\* The same file is uploaded once more, for the next attachment.
UploadedAgain(l) ==
  /\ step[l] = "idle" /\ upload[l] = "gone"
  /\ upload' = [upload EXCEPT ![l] = "ready"] /\ staged' = [staged EXCEPT ![l] = TRUE]
  /\ UNCHANGED <<row, attached, queued, object, linker, sweep, deletes>>

------------------------------------------------------------------------------
\* Collecting: gc.rs, job base.attachment_gc. Each transaction starts with cleanup::start, which waits for any other one.
\* A statement reads its snapshot first and locks rows later; in between a linker may commit. A row that changed meanwhile is
\* read again after the lock, an attachment that came meanwhile is not.

JobReads(name) == job = "none" /\ job' = name /\ seen' = (attached # {})
JobIsOver == job' = "none" /\ seen' = FALSE

\* mark_unreferenced takes the candidate and looks for attachments,
MarkReads ==
  /\ queued /\ JobReads("marking") /\ queued' = FALSE
  /\ UNCHANGED <<row, attached, object, files, linker, picked, cleaned, deletes>>

\* locks the row, marks it `deleting` and starts the grace again; a row that a linker holds is queued again. Commit.
MarkWrites ==
  /\ job = "marking" /\ JobIsOver
  /\ IF row.state = "none" THEN UNCHANGED <<row, queued>>
     ELSE IF SharedByLinker THEN queued' = TRUE /\ UNCHANGED row
     ELSE IF seen THEN UNCHANGED <<row, queued>>
     ELSE row' = [row EXCEPT !.state = "deleting", !.old = FALSE] /\ UNCHANGED queued
  /\ UNCHANGED <<attached, object, files, linker, picked, cleaned, deletes>>

GracePasses ==
  /\ row.state = "deleting" /\ ~row.old /\ row' = [row EXCEPT !.old = TRUE]
  /\ UNCHANGED <<attached, queued, object, files, linker, sweep, deletes>>

\* sweep_mark: a transaction of its own, so that the mark survives a removal that fails.
SweepMarkReads ==
  /\ ~picked /\ JobReads("sweep marking")
  /\ UNCHANGED <<row, attached, queued, object, files, linker, picked, cleaned, deletes>>

Due == row.state = "deleting" /\ row.old /\ ~seen /\ ~SharedByLinker

SweepMarkWrites ==
  /\ job = "sweep marking" /\ JobIsOver
  /\ IF Due THEN row' = [row EXCEPT !.swept = TRUE] /\ picked' = TRUE ELSE UNCHANGED <<row, picked>>
  /\ UNCHANGED <<attached, queued, object, files, linker, cleaned, deletes>>

\* sweep_remove: reads,
RemoveReads ==
  /\ picked /\ JobReads("removing") /\ picked' = FALSE
  /\ UNCHANGED <<row, attached, queued, object, files, linker, cleaned, deletes>>

\* locks the row FOR UPDATE, checks it again and deletes it, not committed; the foreign key refuses while an attachment points to it,
RemoveLocksRow ==
  /\ job = "removing"
  /\ IF Due /\ row.swept /\ attached = {} THEN job' = "row removed" /\ UNCHANGED seen ELSE JobIsOver
  /\ UNCHANGED <<row, attached, queued, object, files, linker, picked, cleaned, deletes>>

\* calls the store's delete_many,
RemoveSendsDelete ==
  /\ job = "row removed" /\ job' = "delete sent" /\ deletes' = deletes \cup {"awaited"}
  /\ UNCHANGED <<row, attached, queued, object, files, linker, seen, picked, cleaned>>

\* the store carries a request out, whoever still waits for it; the client may have sent it twice, and one answer is enough. Only
\* the sweep calls delete_many (rule R of gc.rs); another caller would need its own request and its own step after the answer.
StoreDeletes(request) ==
  /\ request \in deletes /\ object' = FALSE
  /\ \/ deletes' = deletes \ {request}
     \/ DeleteOutlivesSweep /\ request = "awaited" /\ deletes' = {"stray"}
  /\ job' = IF request = "awaited" THEN "object deleted" ELSE job
  /\ UNCHANGED <<row, attached, queued, files, linker, seen, picked, cleaned>>

\* sweep_remove commits when the store has answered.
RemoveCommits ==
  /\ job = "object deleted" /\ JobIsOver /\ row' = NoRow
  /\ UNCHANGED <<attached, queued, object, files, linker, picked, cleaned, deletes>>

\* A maintenance transaction ends without a commit: a store error, a stopped node, a lost database connection. PostgreSQL undoes
\* its changes and releases its locks. A delete request on its way is not called back: the S3 client repeats it for up to three
\* minutes, and a request that was sent can be carried out after the client has gone.
JobEnds ==
  /\ job # "none" /\ JobIsOver /\ cleaned' = Nobody
  /\ queued' = (queued \/ job = "marking")
  /\ deletes' = IF "awaited" \in deletes /\ DeleteOutlivesSweep THEN {"stray"} ELSE deletes \ {"awaited"}
  /\ UNCHANGED <<row, attached, object, files, linker, picked>>

\* A committed removal in the wrong order, only for Broken: the row goes first, the object after the commit.
RemoveCommitsFirst ==
  /\ Broken = "object deleted after the commit" /\ job = "row removed"
  /\ JobIsOver /\ row' = NoRow /\ deletes' = deletes \cup {"stray"}
  /\ UNCHANGED <<attached, queued, object, files, linker, picked, cleaned>>

------------------------------------------------------------------------------
\* Cleaning up uploads: gc.rs clean_staging, job base.attachment_clean_staging.

\* It locks an upload that is consumed, failed or expired; a linker that consumes the upload in an open transaction holds the lock.
CleanLocksUpload(l) ==
  /\ job = "none" /\ job' = "cleaning" /\ cleaned' = l
  /\ upload[l] \in {"consumed", "failed", "expired"}
  /\ ~(source[l] = "upload" /\ (step[l] = "started" \/ Working(l)))
  /\ UNCHANGED <<row, attached, queued, object, files, linker, seen, picked, deletes>>

CleanDeletesStaged ==
  /\ job = "cleaning" /\ job' = "staging cleaned" /\ staged' = [staged EXCEPT ![cleaned] = FALSE]
  /\ UNCHANGED <<row, attached, queued, object, upload, linker, seen, picked, cleaned, deletes>>

\* The bytes of an upload that was not consumed may have been promoted by a transaction that failed: without a row, one is made for
\* the sweep to find. The INSERT waits for an uncommitted row of a linker. Then the upload row goes. Commit.
CleanAdopts ==
  /\ job = "staging cleaned" /\ JobIsOver /\ cleaned' = Nobody
  /\ IF upload[cleaned] = "consumed" \/ row.state # "none" THEN UNCHANGED row
     ELSE ~InsertPending /\ row' = [state |-> "deleting", old |-> FALSE, swept |-> TRUE]
  /\ upload' = [upload EXCEPT ![cleaned] = "gone"]
  /\ UNCHANGED <<attached, queued, object, staged, linker, picked, deletes>>

------------------------------------------------------------------------------
\* Reconciling: gc.rs reconcile_chunk, job base.attachment_reconcile.

ReconcileReads ==
  /\ row.state # "none" /\ JobReads("reconciling")
  /\ UNCHANGED <<row, attached, queued, object, files, linker, picked, cleaned, deletes>>

\* A live row without an attachment is queued; a `deleting` one with an attachment is made live after its bytes were proved.
ReconcileWrites ==
  /\ job = "reconciling" /\ JobIsOver
  /\ queued' = (queued \/ (row.state = "live" /\ ~seen))
  /\ row' = IF row.state = "deleting" /\ seen /\ ~SharedByLinker /\ object THEN Live ELSE row
  /\ UNCHANGED <<attached, object, files, linker, picked, cleaned, deletes>>

------------------------------------------------------------------------------

Next ==
  \/ \E l \in Linkers : LinkerStarts(l)
  \/ \E l \in Linkers : LinkerLocksRow(l)
  \/ \E l \in Linkers : LinkerProvesBytes(l)
  \/ \E l \in Linkers : LinkerRevives(l)
  \/ \E l \in Linkers : LinkerCommits(l)
  \/ \E l \in Linkers : LinkerEnds(l)
  \/ \E l \in Linkers : AttachmentRemoved(l)
  \/ \E l \in Linkers : UploadExpires(l)
  \/ \E l \in Linkers : UploadedAgain(l)
  \/ \E l \in Linkers : CleanLocksUpload(l)
  \/ \E request \in {"awaited", "stray"} : StoreDeletes(request)
  \/ MarkReads \/ MarkWrites \/ GracePasses \/ SweepMarkReads \/ SweepMarkWrites
  \/ RemoveReads \/ RemoveLocksRow \/ RemoveSendsDelete \/ RemoveCommits \/ RemoveCommitsFirst \/ JobEnds
  \/ CleanDeletesStaged \/ CleanAdopts \/ ReconcileReads \/ ReconcileWrites

Spec == Init /\ [][Next]_vars

------------------------------------------------------------------------------
\* The promise: a file that a saved attachment points to is there.

SavedFileIsThere == attached # {} => row.state # "none" /\ object

\* What link.rs relies on when it trusts a live row (its invariant I1).
LiveRowHasItsBytes == row.state = "live" => object

\* Any linker may play any part.
AnyLinker == Permutations(Linkers)

\* Guards against a slip in the model itself: no variable takes a value that the comments above do not name.
ValuesAreKnown ==
  /\ row \in [state : {"none", "live", "deleting"}, old : BOOLEAN, swept : BOOLEAN]
  /\ attached \subseteq Linkers /\ queued \in BOOLEAN /\ object \in BOOLEAN /\ seen \in BOOLEAN /\ picked \in BOOLEAN
  /\ staged \in [Linkers -> BOOLEAN]
  /\ upload \in [Linkers -> {"ready", "expired", "failed", "consumed", "gone"}]
  /\ source \in [Linkers -> {"upload", "stream", "copy"}]
  /\ step \in [Linkers -> {"idle", "started", "row locked", "bytes proved", "row revived", "attached"}]
  /\ saw \in [Linkers -> {"none", "live", "deleting"}]
  /\ job \in {"none", "marking", "sweep marking", "removing", "row removed", "delete sent", "object deleted", "cleaning",
              "staging cleaned", "reconciling"}
  /\ cleaned \in Linkers \cup {Nobody} /\ deletes \subseteq {"awaited", "stray"}
==============================================================================
