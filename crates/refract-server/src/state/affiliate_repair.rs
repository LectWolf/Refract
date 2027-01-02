use super::*;

impl AppState {
    pub(crate) async fn grandfather_affiliate_rates(
        &self,
        existing_before: DateTime<Utc>,
        apply: bool,
    ) -> Result<serde_json::Value, String> {
        if existing_before > Utc::now() {
            return Err("老用户截止时间不能晚于当前时间".into());
        }
        let state = self.clone();
        tokio::spawn(async move {
            let _persist = state.site_persist_lock.lock().await;
            let credentials = state.creds.snapshot_all().await;
            let prices = state.cache.pricing_snapshot().await.list_rules();
            let mut records = state.records.write().await;
            if let Some(applied_at) = records.site_settings.aff_rate_cutover_at {
                return Ok(serde_json::json!({
                    "applied": true, "applied_at": applied_at, "users_updated": 0,
                    "default_rate_bps": records.site_settings.aff_rate_bps,
                }));
            }
            if records.site_settings.aff_rate_bps != LEGACY_AFF_RATE_BPS {
                return Err("当前全局返佣不是 10%，请先核对现有政策".into());
            }
            let existing = |tenant: &TenantRecord| tenant.created_at <= existing_before;
            let count = records.tenants.values().filter(|tenant| existing(tenant)).count();
            if apply {
                let mut snapshot = Self::site_snapshot(&records, credentials, prices);
                for tenant in snapshot.tenants.values_mut().filter(|tenant| existing(tenant)) {
                    tenant.aff_rate_override_bps = Some(LEGACY_AFF_RATE_BPS);
                }
                snapshot.site_settings.aff_rate_bps = DEFAULT_AFF_RATE_BPS;
                snapshot.site_settings.aff_rate_cutover_at = Some(Utc::now());
                if !state.save_site_snapshot(&snapshot).await {
                    return Err("返佣比例保存失败，请核对数据库后重试".into());
                }
                records.tenants = snapshot.tenants;
                records.site_settings = snapshot.site_settings;
            }
            Ok(serde_json::json!({
                "applied": apply, "existing_before": existing_before, "legacy_users": count,
                "legacy_rate_bps": LEGACY_AFF_RATE_BPS, "default_rate_bps": DEFAULT_AFF_RATE_BPS,
            }))
        }).await.map_err(|_| "返佣比例调整任务中断".to_string())?
    }

    pub async fn repair_affiliate_bindings(
        &self,
        apply: bool,
    ) -> Result<AffiliateRepairReport, String> {
        if !apply {
            let records = self.records.read().await;
            return repair_plan(&records).map(|(_, report)| report);
        }
        // Once an application starts, finish the commit even if the HTTP client disconnects.
        let state = self.clone();
        tokio::spawn(async move {
            let _persist = state.site_persist_lock.lock().await;
            let credentials = state.creds.snapshot_all().await;
            let prices = state.cache.pricing_snapshot().await.list_rules();
            let mut records = state.records.write().await;
            let (plan, mut report) = repair_plan(&records)?;
            if !plan.is_empty() {
                let mut snapshot = Self::site_snapshot(&records, credentials, prices);
                for correction in plan {
                    correction.apply(&mut snapshot)?;
                }
                if !state.save_site_snapshot(&snapshot).await {
                    return Err("返利修复保存失败，请核对数据库后重试".into());
                }
                records.tenants = snapshot.tenants;
                records.aff_invites = snapshot.aff_invites;
                records.aff_commissions = snapshot.aff_commissions;
                drop(records);
                state.cache.invalidate_all().await;
            }
            report.applied = true;
            Ok(report)
        })
        .await
        .map_err(|_| "返利修复任务中断".to_string())?
    }
}

struct Correction {
    invitee: Uuid,
    inviter: Uuid,
    payouts: Vec<AffCommissionRecord>,
}

impl Correction {
    fn apply(self, snapshot: &mut SitePersistBlob) -> Result<(), String> {
        let inviter = snapshot
            .tenants
            .get_mut(&self.inviter)
            .ok_or("邀请人不存在")?;
        let code = inviter.aff_code.clone();
        for payout in self.payouts {
            let amount = payout.commission_nano_cny;
            inviter.aff_balance_nano_cny = inviter
                .aff_balance_nano_cny
                .checked_add(amount)
                .ok_or("返利余额超限")?;
            inviter.aff_total_earned_nano_cny = inviter
                .aff_total_earned_nano_cny
                .checked_add(amount)
                .ok_or("返利总额超限")?;
            snapshot.aff_commissions.push(payout);
        }
        let aff = snapshot
            .tenant_aff
            .get_mut(&self.inviter)
            .ok_or("邀请人状态缺失")?;
        aff.2 = inviter.aff_balance_nano_cny;
        aff.3 = inviter.aff_total_earned_nano_cny;
        snapshot
            .tenants
            .get_mut(&self.invitee)
            .ok_or("受邀用户不存在")?
            .invited_by = Some(self.inviter);
        snapshot
            .tenant_aff
            .get_mut(&self.invitee)
            .ok_or("受邀用户状态缺失")?
            .1 = Some(self.inviter);
        for row in snapshot
            .aff_invites
            .iter_mut()
            .filter(|i| i.invitee_id == self.invitee)
        {
            row.aff_code.clone_from(&code);
        }
        Ok(())
    }
}

type Plan = (Vec<Correction>, AffiliateRepairReport);

fn repair_plan(records: &LocalRuntimeRecords) -> Result<Plan, String> {
    let settings = &records.site_settings;
    if !settings.aff_enabled {
        return Err("邀请返利未开启".into());
    }
    let mut report = AffiliateRepairReport {
        applied: false,
        bindings_repaired: 0,
        code_changes: 0,
        payouts: 0,
        commission_nano_cny: 0,
        inviter_totals_nano_cny: BTreeMap::new(),
        review: BTreeMap::new(),
        rate_bps: settings.aff_rate_bps,
    };
    let mut plan = Vec::new();
    let mut invites = BTreeMap::new();
    for row in &records.aff_invites {
        if invites.insert(row.invitee_id, row).is_some() {
            report
                .review
                .insert(row.invitee_id, "邀请记录重复或冲突".into());
        }
    }
    for (&id, invite) in &invites {
        if report.review.contains_key(&id) {
            continue;
        }
        let Some(user) = records.tenants.get(&id) else {
            continue;
        };
        let Some(inviter) = records.tenants.get(&invite.inviter_id) else {
            report.review.insert(id, "邀请人不存在".into());
            continue;
        };
        if id == inviter.id
            || inviter.aff_code.trim().is_empty()
            || records.tenants.values().any(|t| {
                t.id != inviter.id
                    && (t.aff_code.eq_ignore_ascii_case(&inviter.aff_code)
                        || (!invite.aff_code.is_empty()
                            && t.aff_code.eq_ignore_ascii_case(&invite.aff_code)))
            })
        {
            report.review.insert(id, "自邀或邀请码归属不明".into());
            continue;
        }
        let rebind = user.invited_by != Some(inviter.id);
        let change_code = invite.aff_code != inviter.aff_code;
        let payouts = match missing_commissions(records, user, invite, inviter) {
            Ok(payouts) => payouts,
            Err(reason) => {
                report.review.insert(id, reason.into());
                continue;
            }
        };
        if !rebind && !change_code && payouts.is_empty() {
            continue;
        }
        report.bindings_repaired += usize::from(rebind);
        report.code_changes += usize::from(change_code);
        report.payouts += payouts.len();
        for payout in &payouts {
            let recipient = inviter.email.as_ref().unwrap_or(&inviter.username);
            let total = report
                .inviter_totals_nano_cny
                .entry(recipient.clone())
                .or_default();
            *total = total
                .checked_add(payout.commission_nano_cny)
                .ok_or("返利金额超限")?;
            report.commission_nano_cny = report
                .commission_nano_cny
                .checked_add(payout.commission_nano_cny)
                .ok_or("返利总额超限")?;
        }
        plan.push(Correction {
            invitee: id,
            inviter: inviter.id,
            payouts,
        });
    }
    // Recheck the actual plan. A skipped edge may still hold its old binding.
    let changes: HashMap<_, _> = plan.iter().map(|c| (c.invitee, c.inviter)).collect();
    for correction in &plan {
        let mut seen = HashSet::from([correction.invitee]);
        let mut cursor = Some(correction.inviter);
        while let Some(id) = cursor {
            if !seen.insert(id) {
                return Err("修复后邀请链存在循环，请先核对冲突记录".into());
            }
            cursor = changes
                .get(&id)
                .copied()
                .or_else(|| records.tenants.get(&id).and_then(|t| t.invited_by));
        }
    }
    Ok((plan, report))
}

fn missing_commissions(
    records: &LocalRuntimeRecords,
    user: &TenantRecord,
    invite: &AffInviteRecord,
    inviter: &TenantRecord,
) -> Result<Vec<AffCommissionRecord>, &'static str> {
    let mut orders: Vec<_> = records
        .payment_orders
        .iter()
        .filter(|o| {
            o.tenant_id == user.id
                && o.eligible_for_commission()
                && o.paid_at.unwrap_or(o.created_at) >= invite.created_at
        })
        .collect();
    orders.sort_by_key(|o| (o.paid_at.unwrap_or(o.created_at), o.id));
    let mut credits = HashMap::<Uuid, i64>::new();
    let mut legacy_matches = HashSet::new();
    let cap = records.site_settings.aff_max_per_user_nano_cny;
    let mut remaining = if cap > 0 { cap } else { i64::MAX };
    for c in records
        .aff_commissions
        .iter()
        .filter(|c| c.invitee_id == user.id && c.is_online_payment())
    {
        if c.inviter_id != invite.inviter_id || c.commission_nano_cny < 0 {
            return Err("已有返利归属或金额异常");
        }
        remaining = remaining.saturating_sub(c.commission_nano_cny).max(0);
        let id = if let Some(id) = c.payment_order_id {
            if !orders
                .iter()
                .any(|o| o.id == id && o.amount_nano_cny == c.recharge_nano_cny)
            {
                return Err("已有返利关联的订单需要复核");
            }
            id
        } else {
            let mut candidates = orders
                .iter()
                .copied()
                .filter(|o| o.amount_nano_cny == c.recharge_nano_cny);
            let Some(first) = candidates.next() else {
                return Err("旧返利未能关联唯一订单");
            };
            let order = if candidates.next().is_none() {
                first
            } else {
                // Legacy callbacks wrote the commission immediately after payment.
                // Only disambiguate same-amount orders with a unique timestamp match.
                let mut near = orders.iter().copied().filter(|o| {
                    o.amount_nano_cny == c.recharge_nano_cny
                        && o.paid_at.is_some_and(|paid| {
                            (c.created_at - paid).abs() <= chrono::Duration::seconds(1)
                        })
                });
                let matched = near.next().ok_or("同额订单需要复核")?;
                if near.next().is_some() {
                    return Err("同额订单需要复核");
                }
                matched
            };
            if !legacy_matches.insert(order.id) {
                return Err("同额订单需要复核");
            }
            order.id
        };
        let paid = credits.entry(id).or_default();
        *paid = paid
            .checked_add(c.commission_nano_cny)
            .ok_or("已发返利超限")?;
    }
    let mut payouts = Vec::new();
    let mut ids = HashSet::new();
    let mut references = HashSet::new();
    for order in orders {
        let amount = order.amount_nano_cny;
        if !ids.insert(order.id)
            || !references.insert(&order.out_trade_no)
            || amount <= 0
            || order.out_trade_no.is_empty()
        {
            return Err("订单重复或金额异常");
        }
        let settings = &records.site_settings;
        let rate = if settings.aff_rate_cutover_at.is_some_and(|cutover| order.paid_at.unwrap_or(order.created_at) < cutover) {
            LEGACY_AFF_RATE_BPS
        } else {
            effective_aff_rate(settings, inviter)
        };
        let expected = commission_amount(amount, rate);
        let paid = credits.get(&order.id).copied().unwrap_or(0);
        let delta = expected.saturating_sub(paid).min(remaining);
        if delta <= 0 {
            continue;
        }
        let reference = format!("pay:{}", order.out_trade_no);
        let mut ledger = records
            .balance_ledger
            .iter()
            .filter(|e| e.ref_id == reference);
        if !ledger.next().is_some_and(|e| {
            e.tenant_id == user.id && e.display_kind() == "payment" && e.delta_nano_cny == amount
        }) || ledger.next().is_some()
        {
            return Err("缺少唯一对应的支付入账流水");
        }
        remaining -= delta;
        payouts.push(AffCommissionRecord {
            id: Uuid::now_v7().to_string(),
            inviter_id: invite.inviter_id,
            invitee_id: user.id,
            invitee_username: user.username.clone(),
            source_kind: "online_recharge".into(),
            payment_order_id: Some(order.id),
            recharge_nano_cny: amount,
            commission_nano_cny: delta,
            created_at: Utc::now(),
        });
    }
    Ok(payouts)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> (AppState, Uuid, Uuid) {
        let state = AppState::new_local("test");
        let mut records = state.records.write().await;
        records.site_settings.aff_enabled = true;
        records.site_settings.aff_rate_bps = 1250;
        let mut user = records.tenants.values().next().unwrap().clone();
        let inviter = user.id;
        let id = Uuid::now_v7();
        user.id = id;
        user.aff_code = generate_aff_code(id);
        user.invited_by = Some(Uuid::now_v7());
        records.tenants.insert(id, user);
        let time = Utc::now();
        records.aff_invites.push(AffInviteRecord {
            id: "fixture".into(),
            inviter_id: inviter,
            invitee_id: id,
            invitee_username: "user".into(),
            invitee_email: None,
            aff_code: "old".into(),
            created_at: time,
        });
        records.payment_orders.push(
            serde_json::from_value(serde_json::json!({
                "id": Uuid::now_v7(), "out_trade_no": "test", "tenant_id": id,
                "username": "user", "provider_id": "test", "provider_name": "test",
                "provider_type": "test", "amount_nano_cny": 800, "amount_cny": "0.0000008",
                "status": "paid", "notify_url": "", "created_at": time, "paid_at": time, "expires_at": time,
            }))
            .unwrap(),
        );
        records.balance_ledger.push(BalanceLedgerEntry {
            id: Uuid::now_v7(),
            tenant_id: id,
            delta_nano_cny: 800,
            balance_after_nano_cny: 800,
            kind: "recharge".into(),
            reason: "".into(),
            ref_id: "pay:test".into(),
            created_at: time,
        });
        drop(records);
        (state, id, inviter)
    }

    #[tokio::test]
    async fn grandfather_preserves_existing_inviter_rate_and_uses_default_for_new_users() {
        let (state, recent, existing) = fixture().await;
        let cutoff = Utc::now() - chrono::Duration::hours(1);
        {
            let mut records = state.records.write().await;
            records.site_settings.aff_rate_bps = LEGACY_AFF_RATE_BPS;
            records.tenants.get_mut(&existing).unwrap().created_at = cutoff - chrono::Duration::seconds(1);
            records.tenants.get_mut(&recent).unwrap().created_at = cutoff + chrono::Duration::seconds(1);
        }
        let preview = state.grandfather_affiliate_rates(cutoff, false).await.unwrap();
        assert_eq!(preview["legacy_users"], 1);
        assert_eq!(state.records.read().await.site_settings.aff_rate_bps, LEGACY_AFF_RATE_BPS);
        let applied = state.grandfather_affiliate_rates(cutoff, true).await.unwrap();
        assert_eq!(applied["applied"], true);
        let repeated = state.grandfather_affiliate_rates(Utc::now(), true).await.unwrap();
        assert_eq!(repeated["users_updated"], 0);
        let mut records = state.records.write().await;
        assert_eq!(records.site_settings.aff_rate_bps, DEFAULT_AFF_RATE_BPS);
        assert_eq!(records.tenants[&existing].aff_rate_override_bps, Some(LEGACY_AFF_RATE_BPS));
        assert_eq!(records.tenants[&recent].aff_rate_override_bps, None);
        assert!(records.aff_commissions.is_empty());

        records.tenants.get_mut(&recent).unwrap().invited_by = Some(existing);
        let mut order = records.payment_orders[0].clone();
        assert_eq!(credit_payment_commission(&mut records, &order), 80);
        assert_eq!(credit_payment_commission(&mut records, &order), 0);
        records.tenants.get_mut(&existing).unwrap().invited_by = Some(recent);
        order.tenant_id = existing;
        order.id = Uuid::now_v7();
        assert_eq!(credit_payment_commission(&mut records, &order), 40);
    }

    #[tokio::test]
    async fn correct_binding_and_only_credit_the_missing_difference() {
        let (state, id, inviter) = fixture().await;
        {
            let mut records = state.records.write().await;
            records.aff_commissions.push(AffCommissionRecord {
                id: "prior".into(),
                inviter_id: inviter,
                invitee_id: id,
                invitee_username: "user".into(),
                source_kind: "online_recharge".into(),
                payment_order_id: None,
                recharge_nano_cny: 800,
                commission_nano_cny: 65,
                created_at: Utc::now(),
            });
        }
        let preview = state.repair_affiliate_bindings(false).await.unwrap();
        assert_eq!(preview.commission_nano_cny, 35);
        assert_eq!(preview.bindings_repaired, 1);
        assert_ne!(
            state.records.read().await.tenants[&id].invited_by,
            Some(inviter)
        );
        let (a, b) = tokio::join!(
            state.repair_affiliate_bindings(true),
            state.repair_affiliate_bindings(true)
        );
        assert_eq!(a.unwrap().payouts + b.unwrap().payouts, 1);
        let repeated = state.repair_affiliate_bindings(false).await.unwrap();
        assert!(repeated.review.is_empty());
        assert_eq!(repeated.payouts, 0);
        let records = state.records.read().await;
        assert_eq!(records.tenants[&id].invited_by, Some(inviter));
        assert_eq!(records.tenants[&inviter].aff_balance_nano_cny, 35);
        assert_eq!(
            records.aff_invites[0].aff_code,
            records.tenants[&inviter].aff_code
        );
        assert_eq!(
            records.aff_commissions[1].payment_order_id,
            Some(records.payment_orders[0].id)
        );
    }

    #[tokio::test]
    async fn legacy_manual_and_redeem_credits_do_not_consume_the_online_cap() {
        let (state, id, inviter) = fixture().await;
        let mut records = state.records.write().await;
        records.site_settings.aff_max_per_user_nano_cny = 100;
        for source in ["recharge", "redeem"] {
            records.aff_commissions.push(AffCommissionRecord {
                id: source.into(),
                inviter_id: inviter,
                invitee_id: id,
                invitee_username: "user".into(),
                source_kind: source.into(),
                payment_order_id: None,
                recharge_nano_cny: 800,
                commission_nano_cny: 100,
                created_at: Utc::now(),
            });
        }
        let (_, report) = repair_plan(&records).unwrap();
        assert_eq!(report.commission_nano_cny, 100);
        records.tenants.get_mut(&id).unwrap().invited_by = Some(inviter);
        let order = records.payment_orders[0].clone();
        assert_eq!(credit_payment_commission(&mut records, &order), 100);
        assert_eq!(repair_plan(&records).unwrap().1.payouts, 0);
    }

    #[tokio::test]
    async fn equal_payments_match_by_time_and_partial_credits_are_topped_up() {
        let (state, id, inviter) = fixture().await;
        let mut records = state.records.write().await;
        let first = records.payment_orders[0].clone();
        let mut second = first.clone();
        second.id = Uuid::now_v7();
        second.out_trade_no = "second".into();
        second.paid_at = Some(first.created_at + chrono::Duration::days(1));
        records.payment_orders.push(second.clone());
        let mut entry = records.balance_ledger[0].clone();
        entry.id = Uuid::now_v7();
        entry.ref_id = "pay:second".into();
        records.balance_ledger.push(entry);
        records.aff_commissions.push(AffCommissionRecord {
            id: "original".into(),
            inviter_id: inviter,
            invitee_id: id,
            invitee_username: "user".into(),
            source_kind: "payment".into(),
            payment_order_id: None,
            recharge_nano_cny: 800,
            commission_nano_cny: 100,
            created_at: first.created_at + chrono::Duration::milliseconds(30),
        });
        let (plan, report) = repair_plan(&records).unwrap();
        assert_eq!(report.payouts, 1);
        assert_eq!(plan[0].payouts[0].payment_order_id, Some(second.id));
        records.tenants.get_mut(&id).unwrap().invited_by = Some(inviter);
        records.aff_commissions[0].commission_nano_cny = 50;
        assert_eq!(repair_plan(&records).unwrap().1.commission_nano_cny, 150);
        records.payment_orders[1].paid_at = first.paid_at;
        assert!(repair_plan(&records).unwrap().1.review.contains_key(&id));
    }

    #[tokio::test]
    async fn failed_save_and_conflicting_invites_leave_credits_untouched() {
        let (mut state, id, inviter) = fixture().await;
        state.site_state_path = Some(std::env::current_exe().unwrap().join("impossible.json"));
        assert!(state.repair_affiliate_bindings(true).await.is_err());
        let mut records = state.records.write().await;
        assert_ne!(records.tenants[&id].invited_by, Some(inviter));
        assert!(records.aff_commissions.is_empty());
        let duplicate = records.aff_invites[0].clone();
        records.aff_invites.push(duplicate);
        drop(records);
        let report = state.repair_affiliate_bindings(true).await.unwrap();
        assert!(report.review.contains_key(&id));
        assert_eq!(report.payouts, 0);
    }
}
