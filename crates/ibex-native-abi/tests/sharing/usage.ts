import * as inbox from "exact:mod/inbox"
import * as indexer from "exact:mod/indexer"

const page = inbox.messages()
const rows = page.rows(80, 95)
rows[0].seq++
indexer.add(page)
// @ts-expect-error Materialized objects have no native owner.
indexer.add(rows)
page.dispose()

const mutable = new Uint8Array([5, 7])
// @ts-expect-error Mutable buffers require publication.
inbox.echo(mutable)
const shared = inbox.echo(inbox.copySharedBytes(mutable))
// @ts-expect-error Shared views are immutable.
shared[0] = 4
// @ts-expect-error Mutators require a writable snapshot.
shared.fill(3)
inbox.snapshot(shared).fill(3)
