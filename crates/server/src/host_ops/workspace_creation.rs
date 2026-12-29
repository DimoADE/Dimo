use services::services::{
    workspace_bundle::{
        BundleMemberSpec, BundlePreflightIssue, BundlePreflightIssueCode, BundlePreflightRepoSpec,
        BundlePreflightSeverity, LinkedWorktreeRepoInput, WorkspaceBundleError,
        WorkspaceBundleOrchestrator, compute_bundle_container_dir, disambiguate_member_dir_names,
    },
    worktree_manager::WorktreeManager,
    worktree_settings::run_project_workspace_create_command,
};

use super::{
    workspace_bundle::{
        map_workspace_bundle_error, record_initialized_bundle_members,
        resolve_repo_base_branch_sync,
    },
    *,
};

struct ResolvedBundleMember {
    repo: Repo,
    source_project_id: Option<Uuid>,
    base_branch: String,
    include_uncommitted: bool,
    is_primary: bool,
}

impl ServerApplicationDomains {
    pub(super) async fn create_worktree_workspace_for_project_session(
        &self,
        project_id: Uuid,
        name: Option<&str>,
        initial_prompt: Option<&str>,
        repos: &[ProjectSessionRepoInput],
        include_uncommitted: bool,
        linked_worktree_repos: &[LinkedWorktreeRepoInput],
    ) -> Result<Workspace, ApplicationError> {
        if !linked_worktree_repos.is_empty() {
            return self
                .create_multi_repo_bundle_workspace_for_project_session(
                    project_id,
                    name,
                    initial_prompt,
                    repos,
                    include_uncommitted,
                    linked_worktree_repos,
                )
                .await;
        }

        if repos.is_empty() {
            return Err(ApplicationError::bad_request(
                "At least one repository is required",
            ));
        }
        let mut loaded_repos: Vec<(Repo, String, bool)> = Vec::new();
        let mut validation_errors = Vec::new();
        let mut seen = HashSet::new();
        for (idx, input) in repos.iter().enumerate() {
            if !seen.insert(input.repo_id) {
                validation_errors.push(format!("Duplicate repository {}", input.repo_id));
                continue;
            }
            match Repo::find_by_id(&self.pool, input.repo_id)
                .await
                .map_err(internal_error)?
            {
                Some(repo) => {
                    let git = self.deployment.git().clone();
                    let repo_path = repo.path.clone();
                    let target_branch = input.target_branch.clone();
                    match tokio::task::spawn_blocking(move || {
                        git.resolve_workspace_branch(&repo_path, Some(&target_branch))
                    })
                    .await
                    .map_err(internal_error)?
                    {
                        Ok(target_branch) => loaded_repos.push((repo, target_branch, idx == 0)),
                        Err(error) => validation_errors.push(format!("{}: {error}", repo.name)),
                    }
                }
                None => validation_errors.push(format!("Repository {} not found", input.repo_id)),
            }
        }
        if !validation_errors.is_empty() {
            return Err(ApplicationError::bad_request(validation_errors.join("; ")));
        }
        let disambiguation_inputs: Vec<(Uuid, PathBuf, String)> = loaded_repos
            .iter()
            .map(|(repo, _, _)| (repo.id, repo.path.clone(), repo.name.clone()))
            .collect();
        let dir_names = disambiguate_member_dir_names(&disambiguation_inputs);
        let validated_repos: Vec<CreateWorkspaceRepoMember> = loaded_repos
            .iter()
            .map(
                |(repo, target_branch, is_primary)| CreateWorkspaceRepoMember {
                    repo_id: repo.id,
                    target_branch: target_branch.clone(),
                    member_dir_name: dir_names.get(&repo.id).cloned(),
                    source_project_id: Some(project_id),
                    is_primary: *is_primary,
                },
            )
            .collect();
        let workspace_title = derive_workspace_seed_title(name, initial_prompt);
        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id,
                title: workspace_title.clone(),
                description: initial_prompt.map(ToOwned::to_owned),
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(internal_error)?;
        let workspace_id = Uuid::new_v4();
        let result = async {
            let agent_working_dir = if let [(repo, _, _)] = loaded_repos.as_slice() {
                let dir_name = dir_names
                    .get(&repo.id)
                    .cloned()
                    .unwrap_or_else(|| repo.name.clone());
                Some(match repo.default_working_dir.as_deref() {
                    Some(subdir) if !subdir.trim().is_empty() => PathBuf::from(&dir_name)
                        .join(subdir)
                        .to_string_lossy()
                        .into_owned(),
                    _ => dir_name,
                })
            } else {
                None
            };
            let branch = self
                .deployment
                .container()
                .git_branch_from_workspace(&workspace_id, &workspace_title)
                .await;
            let workspace = Workspace::create(
                &self.pool,
                &CreateWorkspace {
                    project_id,
                    parent_workspace_id: None,
                    branch,
                    container_ref: None,
                    use_worktree: true,
                    agent_working_dir,
                },
                workspace_id,
                task.id,
            )
            .await
            .map_err(internal_error)?;
            Workspace::update(
                &self.pool,
                workspace.id,
                None,
                None,
                Some(workspace_title.as_str()),
            )
            .await
            .map_err(internal_error)?;
            WorkspaceRepo::create_many_members(&self.pool, workspace.id, &validated_repos)
                .await
                .map_err(internal_error)?;
            let workspace = Workspace::find_by_id(&self.pool, workspace.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| {
                    ApplicationError::not_found(format!("workspace {}", workspace.id))
                })?;
            self.deployment
                .container()
                .provision(&workspace, include_uncommitted)
                .await
                .map_err(map_workspace_git_error)?;
            Workspace::find_by_id(&self.pool, workspace.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found(format!("workspace {}", workspace.id)))
        }
        .await;
        if let Err(error) = result {
            let persisted = Workspace::find_by_id(&self.pool, workspace_id)
                .await
                .map_err(internal_error)?;
            if persisted
                .as_ref()
                .is_none_or(|workspace| workspace.container_ref.is_none())
            {
                Workspace::delete(&self.pool, workspace_id)
                    .await
                    .map_err(internal_error)?;
                Task::delete(&self.pool, task.id)
                    .await
                    .map_err(internal_error)?;
            }
            return Err(error);
        }
        result
    }

    async fn create_multi_repo_bundle_workspace_for_project_session(
        &self,
        project_id: Uuid,
        name: Option<&str>,
        initial_prompt: Option<&str>,
        repos: &[ProjectSessionRepoInput],
        include_uncommitted: bool,
        linked_worktree_repos: &[LinkedWorktreeRepoInput],
    ) -> Result<Workspace, ApplicationError> {
        let primary_project = Project::find_by_id(&self.pool, project_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| {
                ApplicationError::not_found(format!("Project {project_id} not found"))
            })?;

        let mut resolved_members: Vec<ResolvedBundleMember> = Vec::new();
        let mut pre_issues: Vec<BundlePreflightIssue> = Vec::new();

        if repos.is_empty() {
            let project_repos = ProjectRepo::find_repos_for_project(&self.pool, project_id)
                .await
                .map_err(internal_error)?;
            if project_repos.is_empty() {
                return Err(ApplicationError::bad_request(
                    "At least one repository is required",
                ));
            }
            for (idx, repo) in project_repos.into_iter().enumerate() {
                let git = self.deployment.git().clone();
                let repo_clone = repo.clone();
                let base_branch = tokio::task::spawn_blocking(move || {
                    resolve_repo_base_branch_sync(&git, &repo_clone, None)
                })
                .await
                .map_err(internal_error)?;
                resolved_members.push(ResolvedBundleMember {
                    repo,
                    source_project_id: Some(project_id),
                    base_branch,
                    include_uncommitted,
                    is_primary: idx == 0,
                });
            }
        } else {
            for (idx, input) in repos.iter().enumerate() {
                match Repo::find_by_id(&self.pool, input.repo_id)
                    .await
                    .map_err(internal_error)?
                {
                    Some(repo) => {
                        let git = self.deployment.git().clone();
                        let repo_clone = repo.clone();
                        let explicit = input.target_branch.clone();
                        let base_branch = tokio::task::spawn_blocking(move || {
                            resolve_repo_base_branch_sync(&git, &repo_clone, Some(&explicit))
                        })
                        .await
                        .map_err(internal_error)?;
                        resolved_members.push(ResolvedBundleMember {
                            repo,
                            source_project_id: Some(project_id),
                            base_branch,
                            include_uncommitted,
                            is_primary: idx == 0,
                        });
                    }
                    None => pre_issues.push(BundlePreflightIssue {
                        project_id: Some(project_id),
                        repo_id: Some(input.repo_id),
                        display_name: input.repo_id.to_string(),
                        code: BundlePreflightIssueCode::DirectoryMissing,
                        severity: BundlePreflightSeverity::Error,
                        message: format!("Repository {} not found", input.repo_id),
                    }),
                }
            }
        }

        for linked in linked_worktree_repos {
            match Project::find_by_id(&self.pool, linked.project_id)
                .await
                .map_err(internal_error)?
            {
                None => pre_issues.push(BundlePreflightIssue {
                    project_id: Some(linked.project_id),
                    repo_id: None,
                    display_name: linked.project_id.to_string(),
                    code: BundlePreflightIssueCode::DirectoryMissing,
                    severity: BundlePreflightSeverity::Error,
                    message: format!("Linked project {} not found", linked.project_id),
                }),
                Some(project) => {
                    let project_repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                        .await
                        .map_err(internal_error)?;
                    let Some(repo) = project_repos.into_iter().next() else {
                        pre_issues.push(BundlePreflightIssue {
                            project_id: Some(project.id),
                            repo_id: None,
                            display_name: project.name.clone(),
                            code: BundlePreflightIssueCode::NotAGitRepo,
                            severity: BundlePreflightSeverity::Error,
                            message: format!(
                                "Linked project '{}' is not a Git repository",
                                project.name
                            ),
                        });
                        continue;
                    };
                    let git = self.deployment.git().clone();
                    let repo_clone = repo.clone();
                    let explicit = linked.base_branch.clone();
                    let base_branch = tokio::task::spawn_blocking(move || {
                        resolve_repo_base_branch_sync(&git, &repo_clone, explicit.as_deref())
                    })
                    .await
                    .map_err(internal_error)?;
                    resolved_members.push(ResolvedBundleMember {
                        repo,
                        source_project_id: Some(project.id),
                        base_branch,
                        include_uncommitted: linked.include_uncommitted,
                        is_primary: false,
                    });
                }
            }
        }

        let workspace_title = derive_workspace_seed_title(name, initial_prompt);
        let workspace_id = Uuid::new_v4();
        let branch = self
            .deployment
            .container()
            .git_branch_from_workspace(&workspace_id, &workspace_title)
            .await;

        // When pre-resolution already collected errors (missing projects/repos), run
        // preflight once here so all issues are aggregated without fail-fast. When
        // pre_issues is empty, defer preflight to `create_bundle` so it runs only once.
        if !pre_issues.is_empty() {
            let preflight_specs: Vec<BundlePreflightRepoSpec> = resolved_members
                .iter()
                .map(|member| BundlePreflightRepoSpec {
                    project_id: member.source_project_id,
                    repo_id: Some(member.repo.id),
                    display_name: member.repo.display_name.clone(),
                    repo_path: member.repo.path.clone(),
                    base_branch: member.base_branch.clone(),
                    include_uncommitted: member.include_uncommitted,
                    is_primary: member.is_primary,
                })
                .collect();
            let mut preflight = WorkspaceBundleOrchestrator::preflight_bundle(
                self.deployment.git(),
                &branch,
                &preflight_specs,
            )
            .await
            .map_err(map_workspace_bundle_error)?;
            pre_issues.extend(preflight.issues);
            preflight.issues = pre_issues;
            preflight.ok = false;
            return Err(map_workspace_bundle_error(
                WorkspaceBundleError::PreflightFailed(preflight),
            ));
        }

        let disambiguation_inputs: Vec<(Uuid, PathBuf, String)> = resolved_members
            .iter()
            .map(|member| {
                (
                    member.repo.id,
                    member.repo.path.clone(),
                    member.repo.name.clone(),
                )
            })
            .collect();
        let dir_names = disambiguate_member_dir_names(&disambiguation_inputs);

        let container_dir = compute_bundle_container_dir(
            &WorktreeManager::get_worktree_base_dir(),
            &primary_project.name,
            workspace_id,
        );

        let primary_member = resolved_members
            .iter()
            .find(|member| member.is_primary)
            .or_else(|| resolved_members.first())
            .ok_or_else(|| ApplicationError::bad_request("At least one repository is required"))?;
        let primary_dir_name = dir_names
            .get(&primary_member.repo.id)
            .cloned()
            .unwrap_or_else(|| primary_member.repo.name.clone());
        let agent_working_dir = Some(match primary_member.repo.default_working_dir.as_deref() {
            Some(subdir) if !subdir.trim().is_empty() => PathBuf::from(&primary_dir_name)
                .join(subdir)
                .to_string_lossy()
                .into_owned(),
            _ => primary_dir_name,
        });

        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id,
                title: workspace_title.clone(),
                description: initial_prompt.map(ToOwned::to_owned),
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(internal_error)?;

        let mut created_workspace: Option<Workspace> = None;
        let mut bundle_created = false;
        let result: Result<Workspace, ApplicationError> = async {
            let workspace = Workspace::create(
                &self.pool,
                &CreateWorkspace {
                    project_id,
                    parent_workspace_id: None,
                    branch: branch.clone(),
                    container_ref: Some(container_dir.to_string_lossy().into_owned()),
                    use_worktree: true,
                    agent_working_dir,
                },
                workspace_id,
                task.id,
            )
            .await
            .map_err(internal_error)?;
            Workspace::update(
                &self.pool,
                workspace.id,
                None,
                None,
                Some(workspace_title.as_str()),
            )
            .await
            .map_err(internal_error)?;

            let db_members: Vec<CreateWorkspaceRepoMember> = resolved_members
                .iter()
                .map(|member| CreateWorkspaceRepoMember {
                    repo_id: member.repo.id,
                    target_branch: member.base_branch.clone(),
                    member_dir_name: dir_names.get(&member.repo.id).cloned(),
                    source_project_id: member.source_project_id,
                    is_primary: member.is_primary,
                })
                .collect();
            WorkspaceRepo::create_many_members(&self.pool, workspace.id, &db_members)
                .await
                .map_err(internal_error)?;
            created_workspace = Some(workspace.clone());

            let bundle_specs: Vec<BundleMemberSpec> = resolved_members
                .iter()
                .map(|member| BundleMemberSpec {
                    repo: member.repo.clone(),
                    source_project_id: member.source_project_id,
                    member_dir_name: dir_names
                        .get(&member.repo.id)
                        .cloned()
                        .unwrap_or_else(|| member.repo.name.clone()),
                    base_branch: member.base_branch.clone(),
                    include_uncommitted: member.include_uncommitted,
                    is_primary: member.is_primary,
                })
                .collect();

            WorkspaceBundleOrchestrator::create_bundle(
                self.writer_pool(),
                self.deployment.git(),
                &workspace,
                &container_dir,
                &bundle_specs,
            )
            .await
            .map_err(map_workspace_bundle_error)?;
            bundle_created = true;

            for spec in &bundle_specs {
                if let Some(copy_files) = spec
                    .repo
                    .copy_files
                    .as_deref()
                    .map(str::trim)
                    .filter(|files| !files.is_empty())
                {
                    let member_worktree = container_dir.join(&spec.member_dir_name);
                    if let Err(error) = self
                        .deployment
                        .container()
                        .copy_project_files(&spec.repo.path, &member_worktree, copy_files)
                        .await
                    {
                        tracing::warn!(
                            workspace_id = %workspace.id,
                            repo_id = %spec.repo.id,
                            %error,
                            "best-effort copy_files failed for bundle member"
                        );
                    }
                }
                let mut repo_for_hook = spec.repo.clone();
                repo_for_hook.name = spec.member_dir_name.clone();
                if let Err(error) = run_project_workspace_create_command(
                    self.deployment.settings_path(),
                    spec.source_project_id.unwrap_or(project_id),
                    workspace.id,
                    &container_dir,
                    std::slice::from_ref(&repo_for_hook),
                )
                .await
                {
                    tracing::warn!(
                        workspace_id = %workspace.id,
                        repo_id = %spec.repo.id,
                        %error,
                        "best-effort workspace create command failed for bundle member"
                    );
                }
            }

            let initialized_repo_ids: Vec<Uuid> =
                bundle_specs.iter().map(|spec| spec.repo.id).collect();
            record_initialized_bundle_members(
                &container_dir,
                &initialized_repo_ids,
                bundle_specs.iter().any(|spec| spec.include_uncommitted),
            )
            .await
            .map_err(internal_error)?;

            Workspace::mark_setup_completed(&self.pool, workspace.id)
                .await
                .map_err(internal_error)?;

            Workspace::find_by_id(&self.pool, workspace.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found(format!("workspace {}", workspace.id)))
        }
        .await;

        if let Err(error) = result {
            if bundle_created
                && let Some(ref created_ws) = created_workspace
                && let Err(cleanup_error) = WorkspaceBundleOrchestrator::delete_bundle(
                    self.writer_pool(),
                    self.deployment.git(),
                    created_ws,
                    true,
                    false,
                    true,
                )
                .await
            {
                tracing::warn!(
                    workspace_id = %created_ws.id,
                    %cleanup_error,
                    "best-effort bundle cleanup failed after post-bundle workspace creation error"
                );
            }
            let _ = Workspace::delete(&self.pool, workspace_id).await;
            let _ = Task::delete(&self.pool, task.id).await;
            return Err(error);
        }

        result
    }
}
