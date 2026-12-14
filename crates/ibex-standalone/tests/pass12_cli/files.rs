//! @ref LLP 0019.003#41-file-io — metadata and ownership in a live filesystem.
use super::{TempDir, run_node_fixture};

#[test]
fn node_unix_process_ids_and_file_ownership() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new("node_unix");
    let entry = dir.path().join("ownership.cjs");
    std::fs::write(
        &entry,
        r#"const fs = require("fs");
const filename = process.argv[1];
const fd = fs.openSync(filename, "r");
const ids = [process.getuid(), process.getgid(), process.geteuid(), process.getegid()];
ids.push(process.getgroups().includes(process.getegid()));
for (const stat of [fs.statSync(filename), fs.lstatSync(filename), fs.fstatSync(fd)]) {
  ids.push(stat.uid, stat.gid);
}
fs.closeSync(fd);
console.log(ids.join(","));"#,
    )
    .unwrap();
    let meta = std::fs::metadata(&entry).unwrap();
    let pair = format!("{},{}", meta.uid(), meta.gid());
    let (uid, gid, euid, egid) = unsafe {
        (
            libc::getuid(),
            libc::getgid(),
            libc::geteuid(),
            libc::getegid(),
        )
    };
    assert_eq!(
        run_node_fixture(&dir, "ownership.cjs", &[]),
        format!("{uid},{gid},{euid},{egid},true,{pair},{pair},{pair}\n")
    );
}

#[test]
fn ownership_on_paths_open_files_and_dangling_symlinks() {
    let dir = TempDir::new("ownership");
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import {chown, chownSync, fchownSync, lchownSync, writeFileSync, symlinkSync, statSync} from 'node:fs';
import {chown as setOwner, lchown, open} from 'node:fs/promises';
import assert from 'node:assert/strict';
const path = new URL('file',import.meta.url), link = new URL('link',import.meta.url);
writeFileSync(path,'abc');
const {uid,gid} = statSync(path);
chownSync(path,uid,gid);
await setOwner(path,-1,gid);
await new Promise((resolve,reject)=>chown(path,uid,-1,e=>e?reject(e):resolve()));
const handle = await open(path,'r+');
const fd = handle.fd;
fchownSync(fd,-1,0xffffffff);
await handle.chown(uid,gid);
assert.equal((await handle.stat()).uid,uid);
assert.equal((await handle.stat()).gid,gid);
await handle.close();
assert.throws(()=>fchownSync(fd,-1,-1),{code:'EBADF'});
symlinkSync('no-target',link);
lchownSync(link,-1,-1);
await lchown(link,uid,gid);
await assert.rejects(setOwner(link,uid,gid),{code:'ENOENT',syscall:'chown'});
assert.throws(()=>chownSync(path,2**32,-1),{code:'ERR_OUT_OF_RANGE'});
assert.throws(()=>chownSync(path,-1,'0'),{code:'ERR_INVALID_ARG_TYPE'});
console.log('ok');
"#,
    )
    .unwrap();
    assert_eq!(run_node_fixture(&dir, "main.mjs", &[]), "ok\n");
}
