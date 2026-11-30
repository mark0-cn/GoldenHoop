use super::*;

impl NativeVolumeStore {
    pub(super) fn lease_headers(&self) -> Result<Vec<(LeaseHeader, Option<LeaseRecord>)>> {
        let mut values = Vec::new();
        for scope in self.root.scopes()? {
            for id in scope.names("lease-", ".lock")? {
                if values.len() >= MAX_LEASES {
                    return Err(invalid("native attachment history exceeds bound").into());
                }
                let header: LeaseHeader = scope
                    .read(&lease_mutex(id))?
                    .ok_or_else(|| invalid("native attachment header disappeared"))?;
                self.validate_lease_header(&scope, &lease_mutex(id), &header)?;
                let record: Option<LeaseRecord> = scope.read(&lease_record(id))?;
                if let Some(record) = &record {
                    record.validate(&self.root)?;
                    if record.request != header.request
                        || record.mutex != scope.identity(&lease_mutex(id))?
                    {
                        return Err(invalid(
                            "native attachment original request or permanent mutex changed",
                        )
                        .into());
                    }
                }
                values.push((header, record));
            }
        }
        Ok(values)
    }
    pub(super) fn open_leases(&self, volume: Uuid) -> Result<Vec<ManagedVolumeAttachment>> {
        Ok(self
            .lease_headers()?
            .into_iter()
            .filter(|(h, r)| {
                h.request.volume.volume == volume && r.as_ref().is_none_or(|r| !r.closed)
            })
            .map(|(h, _)| h.request)
            .collect())
    }
    pub(super) fn recover_all_headers(&self) -> Result<()> {
        for scope in self.root.scopes()? {
            scope.recover_headers(|name, bytes| self.validate_pending(&scope, name, bytes))?;
        }
        Ok(())
    }
    /// Native reservation only: this format cannot dispatch an alias, open a
    /// writable backing for a VMM, or claim that a guest mount exists.
    pub fn reserve_attachment(
        &self,
        request: &ManagedVolumeAttachment,
    ) -> Result<NativeVolumeLeaseStatus> {
        request.validate()?;
        self.request(&request.volume)?;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let volume_scope = self.root.scope(request.volume.volume)?;
        self.recover(
            &volume_scope,
            &[
                &volume_record(request.volume.volume),
                &volume_mutex(request.volume.volume),
            ],
        )?;
        let volume = self
            .load(&volume_scope, &request.volume)?
            .ok_or_else(|| invalid("native volume must exist before attachment reservation"))?;
        let (_volume, volume) = self.locked_record(&volume_scope, &request.volume, volume)?;
        let scope = self.root.scope(request.attachment)?;
        self.recover(
            &scope,
            &[
                &lease_mutex(request.attachment),
                &lease_record(request.attachment),
            ],
        )?;
        let header = LeaseHeader {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
        };
        if let Some(old) = scope.read::<LeaseRecord>(&lease_record(request.attachment))? {
            old.validate(&self.root)?;
            if old.request != *request {
                return Err(invalid("native attachment original identity conflicts").into());
            }
            let _lease =
                scope.mutex(&lease_mutex(request.attachment), &header, Some(&old.mutex))?;
            return Ok(old.status());
        }
        if scope.exists(&lease_mutex(request.attachment))? {
            return Err(invalid(
                "native attachment original reservation is unconfirmed; no replay",
            )
            .into());
        }
        self.ready(&volume_scope, &volume)?;
        let reference = volume.reference.as_ref().expect("ready reference");
        if request.reference_sha256 != reference.fingerprint()?
            || reference
                .restored
                .as_ref()
                .is_some_and(|origin| origin.read_only != request.read_only)
        {
            return Err(invalid("native attachment refers to another original backing").into());
        }
        let all = self.lease_headers()?;
        for (old, value) in &all {
            if value.as_ref().is_some_and(|r| r.closed) {
                continue;
            }
            let old = &old.request;
            if old.target == request.target && old.mount_name == request.mount_name {
                return Err(invalid("native target mount name is already reserved").into());
            }
            if old.volume.volume == request.volume.volume
                && (!old.read_only || !request.read_only || old.target == request.target)
            {
                return Err(invalid(
                    "native backing writer, shared reader or alias lease conflicts",
                )
                .into());
            }
        }
        if all.len() >= MAX_LEASES {
            return Err(invalid("native attachment history exceeds bound").into());
        }
        let (_lease, mutex) = scope.mutex(&lease_mutex(request.attachment), &header, None)?;
        let record = LeaseRecord {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
            mutex,
            closed: false,
            dispatched: false,
            alias: None,
        };
        record.validate(&self.root)?;
        scope.write(&lease_record(request.attachment), &record, false)?;
        Ok(record.status())
    }
    /// Closing an undispatched lease is permanent even if the reserve request
    /// arrives later. Future alias support must upgrade this store format first.
    pub fn close_attachment(
        &self,
        request: &ManagedVolumeAttachment,
    ) -> Result<NativeVolumeLeaseStatus> {
        request.validate()?;
        self.request(&request.volume)?;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let volume_scope = self.root.scope(request.volume.volume)?;
        self.recover(
            &volume_scope,
            &[
                &volume_record(request.volume.volume),
                &volume_mutex(request.volume.volume),
            ],
        )?;
        let volume = self.load(&volume_scope, &request.volume)?;
        let _volume = volume
            .map(|v| self.locked_record(&volume_scope, &request.volume, v))
            .transpose()?;
        let scope = self.root.scope(request.attachment)?;
        self.recover(
            &scope,
            &[
                &lease_mutex(request.attachment),
                &lease_record(request.attachment),
            ],
        )?;
        let header = LeaseHeader {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
        };
        let old: Option<LeaseRecord> = scope.read(&lease_record(request.attachment))?;
        if !scope.exists(&lease_mutex(request.attachment))? {
            // Closure may precede creation, but it cannot bind a second volume
            // request to an already-spent identity or overfill permanent history.
            let (_, _, requests) = self.inventory()?;
            admit_history(&request.volume, &requests)?;
            if self.lease_headers()?.len() >= MAX_LEASES {
                return Err(invalid(
                    "native attachment history is full; existing leases may still close",
                )
                .into());
            }
        }
        let (_lease, mutex) = scope.mutex(
            &lease_mutex(request.attachment),
            &header,
            old.as_ref().map(|r| &r.mutex),
        )?;
        let replace = old.is_some();
        let mut record = if let Some(old) = old {
            old.validate(&self.root)?;
            if old.request != *request {
                return Err(invalid("native attachment closure identity conflicts").into());
            }
            if old.alias.is_some() && !old.closed {
                return Err(invalid(
                    "VM-owned attachment requires positive original alias and VMM collection",
                )
                .into());
            }
            old
        } else {
            LeaseRecord {
                format: 1,
                store: self.root.store(),
                request: request.clone(),
                mutex,
                closed: true,
                dispatched: false,
                alias: None,
            }
        };
        record.closed = true;
        record.validate(&self.root)?;
        scope.write(&lease_record(request.attachment), &record, replace)?;
        Ok(record.status())
    }

    pub(super) fn claim_alias(
        &self,
        request: &ManagedVolumeAttachment,
        generation: Uuid,
    ) -> Result<()> {
        if generation.is_nil() || self.root.version() != 2 {
            return Err(invalid("native alias claim requires upgraded store identity").into());
        }
        self.reserve_attachment(request)?;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(request.attachment)?;
        self.recover(
            &scope,
            &[
                &lease_mutex(request.attachment),
                &lease_record(request.attachment),
            ],
        )?;
        let mut record: LeaseRecord = scope
            .read(&lease_record(request.attachment))?
            .ok_or_else(|| invalid("native alias original reservation absent"))?;
        record.validate(&self.root)?;
        if record.request != *request
            || record.closed
            || record.dispatched
            || record.alias.is_some_and(|old| old != generation)
        {
            return Err(invalid("native attachment belongs to another alias or is closed").into());
        }
        let header = LeaseHeader {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
        };
        let _lease = scope.mutex(
            &lease_mutex(request.attachment),
            &header,
            Some(&record.mutex),
        )?;
        record.alias = Some(generation);
        record.validate(&self.root)?;
        scope.write(&lease_record(request.attachment), &record, true)
    }
}
