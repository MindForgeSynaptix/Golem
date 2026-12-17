//! Worktree izolace subagentů (docs/04 kap. 5): každý subagent s `isolation: worktree` pracuje
//! ve vlastním `git worktree` na větvi `golem/<agent>-<id>`, takže paralelní úpravy nekolidují.
//!
//! 1. `snapshot` – commit aktuální pracovní kopie **včetně neuložených a nesledovaných změn**
//!    (bez souborů v .gitignore) přes dočasný index; index, větve ani soubory uživatele se nemění.
//! 2. `create` – `git worktree add -b golem/… <složka mimo projekt> <snapshot>`.
//! 3. `finish` – změny subagenta jako **jeden** commit nad snapshotem, worktree se smaže,
//!    větev zůstane k review.
//! 4. `apply` – `git diff snapshot..větev` → `git apply` do pracovní kopie projektu (atomicky:
//!    buď celý patch, nebo nic); historii ani index uživatele nemění. Pak se větev smaže.
//!
//! Autor commitů je „GOLEM <golem@localhost>“ (nepotřebuje nastavení gitu uživatele).

use std::path::{Path, PathBuf};

use crate::git::{git, git_env};

pub const BRANCH_PREFIX: &str = "golem/";

const IDENT: &[(&str, &str)] = &[
    ("GIT_AUTHOR_NAME", "GOLEM"),
    ("GIT_AUTHOR_EMAIL", "golem@localhost"),
    ("GIT_COMMITTER_NAME", "GOLEM"),
    ("GIT_COMMITTER_EMAIL", "golem@localhost"),
];

/// Commit se stavem pracovní kopie (HEAD, když se nic nezměnilo; v repu bez commitů nový kořen).
pub async fn snapshot(repo: &Path) -> Result<String, String> {
    let head = git(repo, &["rev-parse", "--verify", "-q", "HEAD"])
        .await?
        .ok
        .then_some(())
        .map(|_| ());
    let head = match head {
        Some(()) => Some(
            git(repo, &["rev-parse", "HEAD"])
                .await?
                .into_result("rev-parse HEAD")?
                .trim()
                .to_string(),
        ),
        None => None,
    };
    // dočasný index = kopie skutečného (rychlé díky cache statů), skutečný se nemění
    let real_index = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )
    .await?
    .into_result("rev-parse index")?;
    let tmp_index = std::env::temp_dir().join(format!(
        "golem-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let real_index = PathBuf::from(real_index.trim());
    if real_index.exists() {
        std::fs::copy(&real_index, &tmp_index).map_err(|e| format!("kopie indexu: {e}"))?;
    }
    let idx = tmp_index.to_string_lossy().to_string();
    let env: Vec<(&str, &str)> = [("GIT_INDEX_FILE", idx.as_str())]
        .into_iter()
        .chain(IDENT.iter().copied())
        .collect();
    let result = async {
        git_env(repo, &["add", "-A"], &env)
            .await?
            .into_result("add -A")?;
        let tree = git_env(repo, &["write-tree"], &env)
            .await?
            .into_result("write-tree")?
            .trim()
            .to_string();
        if let Some(h) = &head {
            let head_tree = git(repo, &["rev-parse", &format!("{h}^{{tree}}")])
                .await?
                .into_result("rev-parse tree")?;
            if head_tree.trim() == tree {
                return Ok(h.clone());
            }
        }
        let mut args = vec![
            "commit-tree",
            tree.as_str(),
            "-m",
            "golem: snímek pracovní kopie",
        ];
        if let Some(h) = &head {
            args.extend(["-p", h.as_str()]);
        }
        Ok(git_env(repo, &args, &env)
            .await?
            .into_result("commit-tree")?
            .trim()
            .to_string())
    }
    .await;
    let _ = std::fs::remove_file(&tmp_index);
    result
}

/// Vytvoří worktree na nové větvi `branch` ze snímku `base`.
pub async fn create(repo: &Path, base: &str, dir: &Path, branch: &str) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("složka worktree: {e}"))?;
    }
    let d = dir.to_string_lossy().to_string();
    git(repo, &["worktree", "add", "-q", "-b", branch, &d, base])
        .await?
        .into_result("worktree add")
        .map(|_| ())
}

/// Výsledek práce ve worktree.
#[derive(Debug, Clone)]
pub struct Finished {
    pub branch: String,
    pub base: String,
    /// `git diff --stat` změn subagenta (prázdné = beze změn).
    pub stat: String,
    pub files: Vec<String>,
}

/// Změny ve worktree → jeden commit nad `base`, worktree pryč, větev zůstává (bez změn se smaže).
pub async fn finish(
    repo: &Path,
    dir: &Path,
    branch: &str,
    base: &str,
    message: &str,
) -> Result<Finished, String> {
    let commit = async {
        // co subagent případně commitnul sám, se sloučí do jednoho commitu nad snímkem
        git(dir, &["reset", "-q", "--soft", base])
            .await?
            .into_result("reset --soft")?;
        git(dir, &["add", "-A"]).await?.into_result("add -A")?;
        let staged = git(dir, &["diff", "--cached", "--quiet"]).await?;
        if !staged.ok {
            git_env(dir, &["commit", "-q", "--no-verify", "-m", message], IDENT)
                .await?
                .into_result("commit")?;
        }
        Ok::<_, String>(())
    }
    .await;
    let d = dir.to_string_lossy().to_string();
    let removed = git(repo, &["worktree", "remove", "--force", &d]).await;
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
        let _ = git(repo, &["worktree", "prune"]).await;
    }
    commit?;
    removed?;
    let files = changed_files(repo, base, branch).await?;
    let stat = if files.is_empty() {
        let _ = git(repo, &["branch", "-q", "-D", branch]).await;
        String::new()
    } else {
        git(repo, &["diff", "--stat", base, branch])
            .await?
            .into_result("diff --stat")?
    };
    Ok(Finished {
        branch: branch.to_string(),
        base: base.to_string(),
        stat,
        files,
    })
}

/// Soubory změněné na větvi oproti `base`.
pub async fn changed_files(repo: &Path, base: &str, branch: &str) -> Result<Vec<String>, String> {
    Ok(
        git(repo, &["diff", "--name-only", "--no-renames", base, branch])
            .await?
            .into_result("diff --name-only")?
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
    )
}

/// Snímek, ze kterého větev subagenta vznikla (rodič jejího jediného commitu).
pub async fn branch_base(repo: &Path, branch: &str) -> Result<String, String> {
    if !branch.starts_with(BRANCH_PREFIX) || branch.starts_with('-') {
        return Err(format!(
            "{branch:?} není větev subagenta ({BRANCH_PREFIX}…)"
        ));
    }
    Ok(git(repo, &["rev-parse", &format!("{branch}^")])
        .await?
        .into_result("rev-parse")
        .map_err(|_| format!("větev {branch} neexistuje"))?
        .trim()
        .to_string())
}

/// Přenese změny větve do pracovní kopie projektu; při konfliktu nezmění nic.
pub async fn apply(repo: &Path, branch: &str) -> Result<Vec<String>, String> {
    let base = branch_base(repo, branch).await?;
    let files = changed_files(repo, &base, branch).await?;
    let patch = git(repo, &["diff", "--binary", "--no-renames", &base, branch])
        .await?
        .into_result("diff")?;
    if patch.trim().is_empty() {
        return Ok(vec![]);
    }
    let patch_file = std::env::temp_dir().join(format!(
        "golem-patch-{}-{}.diff",
        std::process::id(),
        branch.replace('/', "-")
    ));
    std::fs::write(&patch_file, patch.as_bytes()).map_err(|e| format!("patch: {e}"))?;
    let p = patch_file.to_string_lossy().to_string();
    let out = git(repo, &["apply", "--whitespace=nowarn", &p]).await;
    let _ = std::fs::remove_file(&patch_file);
    let out = out?;
    if !out.ok {
        return Err(format!(
            "změny větve {branch} nejdou čistě aplikovat (soubory se mezitím změnily); nic \
             se nezměnilo. Větev zůstává. Detail: {}",
            out.stderr.trim()
        ));
    }
    let _ = git(repo, &["branch", "-q", "-D", branch]).await;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::temp_repo;

    #[tokio::test]
    async fn snapshot_worktree_finish_apply() {
        let repo = temp_repo("wt").await;
        // neuložená změna a nesledovaný soubor uživatele – musí být ve snímku, index beze změny
        std::fs::write(repo.join("a.txt"), "jedna\nuživatel\n").unwrap();
        std::fs::write(repo.join("u.txt"), "nesledovaný\n").unwrap();
        let status_before = git(&repo, &["status", "--porcelain"]).await.unwrap().stdout;
        let base = snapshot(&repo).await.unwrap();
        assert_eq!(
            git(&repo, &["status", "--porcelain"]).await.unwrap().stdout,
            status_before
        );

        // dva subagenti paralelně v různých worktree
        let wt_root = std::env::temp_dir().join(format!("golem-wts-{}", std::process::id()));
        let (d1, d2) = (wt_root.join("one"), wt_root.join("two"));
        create(&repo, &base, &d1, "golem/one").await.unwrap();
        create(&repo, &base, &d2, "golem/two").await.unwrap();
        // (worktree se vybaluje podle core.autocrlf uživatele – konce řádků se mohou lišit)
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
        assert_eq!(read(d1.join("u.txt")), "nesledovaný\n");
        assert!(
            std::fs::read_to_string(d1.join("a.txt"))
                .unwrap()
                .contains("uživatel")
        );
        std::fs::write(d1.join("b.txt"), "od jedničky\n").unwrap();
        std::fs::write(d2.join("c.txt"), "od dvojky\n").unwrap();
        std::fs::write(d2.join("a.txt"), "jedna\nuživatel\ndvojka\n").unwrap();

        let f1 = finish(&repo, &d1, "golem/one", &base, "one").await.unwrap();
        let f2 = finish(&repo, &d2, "golem/two", &base, "two").await.unwrap();
        assert!(!d1.exists() && !d2.exists());
        assert_eq!(f1.files, vec!["b.txt"]);
        assert_eq!(f2.files, vec!["a.txt", "c.txt"]);

        // projekt se do aplikace nemění
        assert!(!repo.join("b.txt").exists());
        assert_eq!(apply(&repo, "golem/one").await.unwrap(), vec!["b.txt"]);
        assert_eq!(
            apply(&repo, "golem/two").await.unwrap(),
            vec!["a.txt", "c.txt"]
        );
        assert_eq!(read(repo.join("b.txt")), "od jedničky\n");
        assert!(read(repo.join("a.txt")).ends_with("dvojka\n"));
        // soubor projektu s CRLF (typický checkout na Windows) – patch se musí dát aplikovat
        std::fs::write(repo.join("crlf.txt"), "r1\r\nr2\r\n").unwrap();
        let base = snapshot(&repo).await.unwrap();
        let d5 = wt_root.join("five");
        create(&repo, &base, &d5, "golem/five").await.unwrap();
        let c = std::fs::read_to_string(d5.join("crlf.txt")).unwrap();
        std::fs::write(d5.join("crlf.txt"), c.replace("r2", "r2 změna")).unwrap();
        finish(&repo, &d5, "golem/five", &base, "five")
            .await
            .unwrap();
        apply(&repo, "golem/five").await.unwrap();
        assert_eq!(read(repo.join("crlf.txt")), "r1\nr2 změna\n");
        let raw = std::fs::read_to_string(repo.join("crlf.txt")).unwrap();
        assert_eq!(
            raw.matches("\r\n").count(),
            raw.matches('\n').count(),
            "smíšené konce řádků: {raw:?}"
        );
        // větve smazané, HEAD a index uživatele beze změny (změny jen v pracovní kopii)
        let branches = git(&repo, &["branch", "--list", "golem/*"])
            .await
            .unwrap()
            .stdout;
        assert!(branches.trim().is_empty(), "{branches}");
        let log = git(&repo, &["log", "--oneline"]).await.unwrap().stdout;
        assert_eq!(log.lines().count(), 1);

        // bez změn → větev se rovnou smaže
        let base = snapshot(&repo).await.unwrap();
        let d3 = wt_root.join("three");
        create(&repo, &base, &d3, "golem/three").await.unwrap();
        let f3 = finish(&repo, &d3, "golem/three", &base, "x").await.unwrap();
        assert!(f3.files.is_empty());
        assert!(branch_base(&repo, "golem/three").await.is_err());

        // konflikt: soubor se v projektu mezitím změnil → nic se neaplikuje
        let base = snapshot(&repo).await.unwrap();
        let d4 = wt_root.join("four");
        create(&repo, &base, &d4, "golem/four").await.unwrap();
        std::fs::write(d4.join("b.txt"), "subagent\n").unwrap();
        std::fs::write(d4.join("d.txt"), "nový\n").unwrap();
        finish(&repo, &d4, "golem/four", &base, "four")
            .await
            .unwrap();
        std::fs::write(repo.join("b.txt"), "uživatel mezitím\n").unwrap();
        let err = apply(&repo, "golem/four").await.unwrap_err();
        assert!(err.contains("nejdou čistě aplikovat"), "{err}");
        assert!(!repo.join("d.txt").exists());
        assert!(branch_base(&repo, "golem/four").await.is_ok());
        assert!(branch_base(&repo, "main").await.is_err());

        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }
}
