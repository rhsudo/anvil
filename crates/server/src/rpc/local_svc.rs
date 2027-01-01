use super::*;

/// Local repositories (G14): added by folder, read from Git on request.
pub struct LocalSvc {
    pub pool: sqlx::SqlitePool,
    pub repos: local::repos::Repos,
    pub issues: local::issues::Issues,
    pub goals: local::goals::Goals,
    pub forges: Handle<crate::forge::Forges>,
    pub local_prs: Handle<crate::local::prs::LocalPrs>,
    pub local_checks: Handle<crate::local::checks::LocalChecks>,
}

impl LocalSvc {
    /// The repositories with their switches.
    async fn marked(&self, mut repos: Vec<LocalRepo>) -> Result<Vec<LocalRepo>, ConnectError> {
        let synced = self
            .local_prs
            .send(crate::local::prs::AlwaysSynced)
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        let kept = self.repos.keeping_prs().await.map_err(app_error)?;
        for r in &mut repos {
            r.keep_prs = kept.contains(&r.path);
            r.always_sync = synced.contains(&r.path);
            let repo = r.path.clone();
            r.failed_pushes = self
                .local_prs
                .send(crate::local::prs::FailedPushes { repo })
                .await
                .map_err(unavailable)?
                .map_err(app_error)?
                .into_iter()
                .map(crate::review::pr_actions::failed_push)
                .collect();
            // A repository Git can't read has no home to name.
            if let Ok(Some(repo)) = crate::local::issues::origin_repo(&self.forges, &r.path).await {
                r.forgejo_repo = repo;
            }
        }
        Ok(repos)
    }

    /// Runs a folder's working tree (number 0): its runs are keyed by the worktree's top level, and the snapshot is
    /// taken by the run itself.
    async fn run_folder_checks(&self, path: &str) -> ServiceResult<RunLocalChecksResponse> {
        let folder = crate::local::top_level(path).await.map_err(app_error)?;
        let repo = crate::local::prs::main_checkout(&folder)
            .await
            .map_err(app_error)?;
        let head = crate::local::git_text(&folder, &["symbolic-ref", "-q", "--short", "HEAD"])
            .await
            .ok()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "HEAD".into());
        // The base only names `origin/<base>` in the run's event: a folder without a local default branch still runs.
        let base = crate::local::local_default_branch(&folder)
            .await
            .unwrap_or_default();
        let ran = self
            .local_checks
            .send(crate::local::checks::Run {
                repo,
                number: 0,
                head,
                base,
                title: "Local changes".into(),
                sha: String::new(),
                folder,
                tree: String::new(),
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(RunLocalChecksResponse {
            ran: ran.is_some(),
            ..Default::default()
        })
    }
}

fn commands_of(
    c: Vec<crate::proto::anvil::v1::CheckCommand>,
) -> Vec<anvil_core::local::checks::CheckCommand> {
    c.into_iter()
        .map(|c| anvil_core::local::checks::CheckCommand {
            name: c.name,
            command: c.command,
        })
        .collect()
}

fn local_of(l: Option<&LocalRef>) -> Result<local::LocalRef, ConnectError> {
    local::local_ref(l.ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?)
        .map_err(app_error)
}

impl LocalService for LocalSvc {
    async fn create_local_pr(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CreateLocalPrRequest>,
    ) -> ServiceResult<CreateLocalPrResponse> {
        use crate::forge::Forge;
        let r = request.to_owned_message();
        let path = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        let key = crate::forge::local::repo_key(&path);
        let forge = crate::forge::forge_for(&self.forges, &key)
            .await
            .map_err(app_error)?;
        let (number, _) = forge
            .create_pull(&key, r.head.trim(), r.base.trim(), &r.title, &r.body)
            .await
            .map_err(|e| app_error(crate::review::pr::host_error(&key)(e)))?;
        Response::ok(CreateLocalPrResponse {
            path,
            number: u32::try_from(number).unwrap_or_default(),
            ..Default::default()
        })
    }

    async fn list_local_prs(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListLocalPrsRequest>,
    ) -> ServiceResult<ListLocalPrsResponse> {
        let r = request.to_owned_message();
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        let prs = self
            .local_prs
            .send(crate::local::prs::List {
                repo: Some(repo),
                open: true,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(ListLocalPrsResponse {
            prs: prs
                .into_iter()
                .map(|p| LocalPrItem {
                    url: crate::forge::local::pr_url(&p.repo, p.number),
                    number: u32::try_from(p.number).unwrap_or_default(),
                    title: p.title,
                    head: p.head,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    async fn set_always_sync(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetAlwaysSyncRequest>,
    ) -> ServiceResult<SetAlwaysSyncResponse> {
        let r = request.to_owned_message();
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        self.local_prs
            .send(crate::local::prs::SetAlwaysSync {
                repo,
                always: r.always,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetAlwaysSyncResponse::default())
    }

    async fn set_keep_prs(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetKeepPrsRequest>,
    ) -> ServiceResult<SetKeepPrsResponse> {
        let r = request.to_owned_message();
        self.repos
            .set_keep_prs(r.path.trim(), r.keep)
            .await
            .map_err(app_error)?;
        Response::ok(SetKeepPrsResponse::default())
    }

    async fn push_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PushRepoRequest>,
    ) -> ServiceResult<PushRepoResponse> {
        let r = request.to_owned_message();
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        let pushed = self
            .local_prs
            .send(crate::local::prs::Push {
                repo,
                remotes: r.remotes,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(PushRepoResponse {
            results: pushed
                .into_iter()
                .map(|(remote, done)| RemotePush {
                    remote,
                    error: done.err().unwrap_or_default(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    async fn run_local_checks(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RunLocalChecksRequest>,
    ) -> ServiceResult<RunLocalChecksResponse> {
        let r = request.to_owned_message();
        if r.number == 0 {
            return self.run_folder_checks(r.path.trim()).await;
        }
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        let pr = self
            .local_prs
            .send(crate::local::prs::Get {
                repo,
                number: u64::from(r.number),
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        let sha = crate::local::prs::branch_sha(&pr.repo, &pr.head)
            .await
            .map_err(app_error)?;
        let ran = self
            .local_checks
            .send(crate::local::checks::Run {
                repo: pr.repo,
                number: pr.number,
                head: pr.head,
                base: pr.base,
                title: pr.title,
                sha,
                folder: String::new(),
                tree: String::new(),
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(RunLocalChecksResponse {
            ran: ran.is_some(),
            ..Default::default()
        })
    }

    async fn stop_local_checks(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopLocalChecksRequest>,
    ) -> ServiceResult<StopLocalChecksResponse> {
        let r = request.to_owned_message();
        // Number 0 is the folder's working tree: its runs are keyed by the worktree's top level.
        let folder = if r.number == 0 {
            crate::local::top_level(r.path.trim())
                .await
                .map_err(app_error)?
        } else {
            String::new()
        };
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        self.local_checks
            .send(crate::local::checks::Stop {
                repo,
                number: u64::from(r.number),
                folder,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(StopLocalChecksResponse::default())
    }

    async fn save_check_commands(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveCheckCommandsRequest>,
    ) -> ServiceResult<SaveCheckCommandsResponse> {
        let r = request.to_owned_message();
        let repo = crate::local::prs::main_checkout(r.path.trim())
            .await
            .map_err(app_error)?;
        self.local_checks
            .send(crate::local::checks::SaveCommands {
                repo,
                was: commands_of(r.was),
                commands: commands_of(r.commands),
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SaveCheckCommandsResponse::default())
    }

    async fn get_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetLocalRequest>,
    ) -> ServiceResult<GetLocalResponse> {
        Response::ok(GetLocalResponse {
            repos: self
                .marked(local::get_local(&self.repos).await.map_err(app_error)?)
                .await?,
            ..Default::default()
        })
    }

    async fn add_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddRepoRequest>,
    ) -> ServiceResult<AddRepoResponse> {
        let path = self
            .repos
            .add(request.to_owned_message().path.trim())
            .await
            .map_err(app_error)?;
        Response::ok(AddRepoResponse {
            path,
            ..Default::default()
        })
    }

    /// The added repository a folder, an issue, a goal or a Forgejo `owner/name` belongs to; empty when none is added.
    async fn resolve_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ResolveRepositoryRequest>,
    ) -> ServiceResult<ResolveRepositoryResponse> {
        let r = request.to_owned_message();
        let (path, repo) = (r.path.trim(), r.repo.trim());
        let folder = if !path.is_empty() {
            Some(path.to_owned())
        } else if !r.issue_id.is_empty() {
            self.issues.cwd(&r.issue_id).await.map_err(app_error)?
        } else if !r.goal_id.is_empty() {
            self.goals.cwd(&r.goal_id).await.map_err(app_error)?
        } else {
            None
        };
        let path = match folder {
            Some(f) => self.repos.of_folder(&f).await.map_err(app_error)?,
            // Only a request that names nothing else is asked by its `owner/name`.
            None if r.issue_id.is_empty() && r.goal_id.is_empty() && !repo.is_empty() => {
                crate::ai::review::checkout_for(&self.pool, &self.repos, repo)
                    .await
                    .map(|(path, _)| path)
                    .unwrap_or_default()
            }
            None => String::new(),
        };
        Response::ok(ResolveRepositoryResponse {
            path,
            ..Default::default()
        })
    }

    async fn remove_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RemoveRepoRequest>,
    ) -> ServiceResult<RemoveRepoResponse> {
        self.repos
            .remove(&request.to_owned_message().path)
            .await
            .map_err(app_error)?;
        Response::ok(RemoveRepoResponse::default())
    }

    async fn pick_folder(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, PickFolderRequest>,
    ) -> ServiceResult<PickFolderResponse> {
        Response::ok(PickFolderResponse {
            path: local::pick_folder().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn refresh_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RefreshLocalRequest>,
    ) -> ServiceResult<RefreshLocalResponse> {
        Response::ok(RefreshLocalResponse {
            repos: self
                .marked(local::refresh(&self.repos).await.map_err(app_error)?)
                .await?,
            ..Default::default()
        })
    }

    async fn get_fingerprint(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetFingerprintRequest>,
    ) -> ServiceResult<GetFingerprintResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(GetFingerprintResponse {
            fingerprint: local::fingerprint(&r).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_bases(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetBasesRequest>,
    ) -> ServiceResult<GetBasesResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(local::bases(&r).await.map_err(app_error)?)
    }
}
