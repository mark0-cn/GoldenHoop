//! Chunk staging for managed Linux development images whose file RPC limit
//! is smaller than a build. Fixed commands run only inside the original
//! sandbox, with positional parameters and a private, short-lived directory.
use super::*;
use library::Origin;
use transfers::file_url;

const INIT: &str = r#"umask 077
test "$(pwd -P)" = /workspace
mkdir -- "$1"
printf '%s' "$2" > "$1/owner"
"#;
const FINISH: &str = r#"test "$(pwd -P)" = /workspace
test ! -L "$1"
test "$(cat -- "$1/owner")" = "$2"
rm -f -- "$1"/c-?????? "$1/size" "$1/sha" "$1/data" "$1/owner"
rmdir -- "$1"
"#;
const SPLIT: &str = r#"umask 077
test "$(pwd -P)" = /workspace
test "$(realpath -e -- "./$2")" = "/workspace/$2"
test -f "./$2"
n=$(wc -c < "./$2")
test "$n" -gt "$5"
test "$n" -le "$3"
printf '%s' "$n" > "$1/size"
sha256sum < "./$2" | cut -d' ' -f1 > "$1/sha"
split -a 6 -d -b "$4" -- "./$2" "$1/c-"
"#;
const JOIN: &str = r#"umask 077
test "$(pwd -P)" = /workspace
test "$(realpath -e -- "$(dirname -- "./$2")")" = "$(dirname -- "/workspace/$2")"
test ! -L "./$2"
if test -e "./$2";then
  test -f "./$2" && test "$(sha256sum < "./$2" | cut -d' ' -f1)" = "$3" || exit 2
  exit 0
fi
export LC_ALL=C
cat -- "$1"/c-?????? > "$1/data"
test "$(wc -c < "$1/data")" -eq "$4"
test "$(sha256sum < "$1/data" | cut -d' ' -f1)" = "$3"
ln -T -- "$1/data" "./$2"
test "$(sha256sum < "./$2" | cut -d' ' -f1)" = "$3"
"#;

struct Temporary {
    name: String,
    guard: String,
    sid: Uuid,
    m: Member,
    done: bool,
}
impl Temporary {
    async fn prepare(m: &Member, sid: Uuid) -> R<Self> {
        let item = Self {
            name: format!("gh-flow-{}", Uuid::new_v4().simple()),
            guard: Uuid::new_v4().to_string(),
            sid,
            m: m.clone(),
            done: false,
        };
        checkpoint::execute(m, sid, INIT, &[&item.name, &item.guard]).await?;
        Ok(item)
    }
    async fn finish(mut self) -> R<()> {
        checkpoint::execute(&self.m, self.sid, FINISH, &[&self.name, &self.guard]).await?;
        self.done = true;
        Ok(())
    }
    async fn read(&self, name: &str) -> R<String> {
        let url = file_url(self.sid, &format!("{}/{name}", self.name))?;
        let r = self
            .m
            .direct_request(self.m.request(Method::GET, &url)?)
            .await?;
        if !r.status().is_success() {
            return Err(mismatch());
        }
        let data = axum::body::to_bytes(r.into_body(), 256)
            .await
            .map_err(|_| mismatch())?;
        Ok(std::str::from_utf8(&data)
            .map_err(|_| mismatch())?
            .trim()
            .to_owned())
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (member, id, path, tag) = (
            self.m.clone(),
            self.sid,
            self.name.clone(),
            self.guard.clone(),
        );
        tokio::spawn(async move {
            let _ = checkpoint::execute(&member, id, FINISH, &[&path, &tag]).await;
        });
    }
}
impl Context<'_> {
    pub(super) fn can_stage_linux(&self, profile: &str, w: Option<&Workspace>) -> bool {
        !self.bound()
            && w.is_some_and(|w| w.owner == self.actor && !w.settings.memory && !w.settings.vm())
            && matches!(profile, "kubernetes-gvisor" | "kubernetes-kata")
    }
    pub(super) async fn import_large(&self, sid: Uuid, path: &str, origin: Origin) -> R<Entry> {
        let m = self.root.dev_member()?;
        let max = self.max_file().await?;
        let dir = Temporary::prepare(m, sid).await?;
        let result=async{
            checkpoint::execute(m,sid,SPLIT,&[&dir.name,path,&max.to_string(),&CHUNK_BYTES.to_string(),
                &goldenhoop_protocol::WORKSPACE_FILE_LIMIT.to_string()]).await
              .map_err(|_|bad("Check the source file, project quota and free workspace space"))?;
            let n=dir.read("size").await?.parse::<u64>().map_err(|_|mismatch())?;
            if n>max||n<=goldenhoop_protocol::WORKSPACE_FILE_LIMIT{return Err(too_large())}
            let sha=dir.read("sha").await?;
            let prefix=dir.name.clone();
            let m=m.clone();
            let stream=async_stream::stream!{
                for i in 0..n.div_ceil(CHUNK_BYTES as u64){
                   let read=async{
                        let url=file_url(sid,&format!("{prefix}/c-{i:06}"))?;
                        let r=m.direct_request(m.request(Method::GET,&url)?).await?;
                        if !r.status().is_success(){return Err(mismatch())}
                        let b=axum::body::to_bytes(r.into_body(),CHUNK_BYTES).await.map_err(|_|mismatch())?;
                        if b.len() as u64!=(n-i*CHUNK_BYTES as u64).min(CHUNK_BYTES as u64){return Err(mismatch())}
                        Ok(b)
                   }.await;
                   match read{Ok(bytes)=>yield Ok(bytes),Err(_)=>{yield Err(std::io::Error::other("File chunk missing"));return}}
                }
            };
            self.write_body(origin,Body::from_stream(stream),Some(sha)).await
        }.await;
        dir.finish().await?;
        result
    }
    pub(super) async fn send_large(&self, sid: Uuid, file: &Entry, path: &str) -> R<()> {
        if !valid_path(path) {
            return Err(invalid());
        }
        let m = self.root.dev_member()?;
        let dir = Temporary::prepare(m, sid).await?;
        let result = async {
            for (i, part) in self.parts(file).await?.iter().enumerate() {
                let data = self
                    .hub
                    .engine()?
                    .blobs
                    .read(part)
                    .await
                    .map_err(|_| offline())?;
                let url = file_url(sid, &format!("{}/c-{i:06}", dir.name))?;
                let mut req = m.request(Method::PUT, &url)?;
                req.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                );
                req.headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(data.len() as u64));
                req.headers_mut().insert(
                    "x-content-sha256",
                    HeaderValue::from_str(&part.sha256).map_err(|_| mismatch())?,
                );
                *req.body_mut() = Body::from(data);
                let r = m.direct_request(req).await?;
                if !r.status().is_success()
                    || !r
                        .headers()
                        .get("x-content-sha256")
                        .is_some_and(|h| h.as_bytes() == part.sha256.as_bytes())
                {
                    return Err(mismatch());
                }
            }
            checkpoint::execute(
                m,
                sid,
                JOIN,
                &[&dir.name, path, &file.sha256, &file.size.to_string()],
            )
            .await
            .map_err(|_| bad("Confirm the destination is writable and no different file exists"))
        }
        .await;
        dir.finish().await?;
        result
    }
}
