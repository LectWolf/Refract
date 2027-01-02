# 在线维护接口

## 运行中调用 PostgreSQL

单主机在 /data/refract 设置独立密钥文件。现有密钥确认权限后可从原目录迁入。

```sh
cd /data/refract
install -d -m 0750 -o root -g 10001 maintenance
if [ ! -e maintenance/maintenance.token ]; then
  (umask 077; set -C; openssl rand -hex 32 > maintenance/maintenance.token)
fi
chown root:10001 maintenance/maintenance.token
chmod 0640 maintenance/maintenance.token
```

在 .env 中设置 `REFRACT_MAINTENANCE_TOKEN_FILE=/app/maintenance/maintenance.token`。外部数据库 Compose 将 maintenance 目录以只读方式挂载。单独运行二进制时设置实际文件路径即可。

支持此功能的 Refract 在启动时读取密钥，监听容器内的 `127.0.0.1:5174`。通过 SSH 登录应用服务器后，用 `docker exec` 调用。该端口无需发布，也无需在反代中配置。

`POST /v1/postgresql/sql` 接收 `{"sql":"..."}`，使用 Refract 配置的 PostgreSQL 账号在独立连接执行 SQL。支持多条语句，不按关键字或表名筛选。执行权限由 PostgreSQL 账号的授权决定。可以按操作需要自行在 SQL 中写 `BEGIN` 和 `COMMIT`。

```sh
docker exec -i refract sh -c '
  curl -fsSN --header "Content-Type: application/json" --header @/dev/fd/3 \
    --data-binary @- http://127.0.0.1:5174/v1/postgresql/sql 3<<EOF
Authorization: Bearer $(cat /app/maintenance/maintenance.token)
EOF
' <<'JSON'
{"sql":"SELECT current_database(), current_user; SELECT count(*) FROM request_logs WHERE created_at >= now() - interval '10 minutes';"}
JSON
```

结果逐行返回 NDJSON。`row` 含列信息及文本形式的 PostgreSQL 值，SQL NULL 返回 JSON null。`statement` 给出受影响的行数。脚本执行成功时最后一行是 `done`，执行失败时是含 SQLSTATE 的 `error`。自动化应读取结束帧来判断执行结果。

对 PostgreSQL 直接查询的表，更新提交后即可读到新数据。应用内存持有的状态需要同步更新，例如 `runtime_v1` 中的补偿账本会由运行中的应用定期写回。已有运行中操作可用于保持内存和 PostgreSQL 一致。

## 运行中修改补偿说明

将目标记录的公开账单 ID、存储中的原说明和新说明保存为 `notes.json`。可一次提交多条。原说明可用同一密钥通过 `GET /v1/compensation/notes/{id}` 查询，用于检查记录有没有被其他操作修改。

```json
{
  "edits": [
    {
      "id": "00000000-0000-0000-0000-000000000001",
      "expected_reason": "低倍率补偿",
      "reason": "低缓存补偿"
    }
  ]
}
```

```sh
docker exec -i refract sh -c '
  curl -fsS --header "Content-Type: application/json" --header @/dev/fd/3 \
    --data-binary @- http://127.0.0.1:5174/v1/compensation/notes 3<<EOF
Authorization: Bearer $(cat /app/maintenance/maintenance.token)
EOF
' < notes.json
```

接口校验整批记录后保存，并返回 `updated_ids`。重试已完成的批次会返回空列表。原说明冲突时返回 HTTP 409，服务正在排空时返回 HTTP 503。账单金额、余额和入账时间照常保留。

## 返利修复

管理员可从运行中的服务预览和应用返利修复。应用时在快照锁和记录写锁下重新核对，将候选快照持久化成功后再更新内存。

## 请求

    POST /admin/maintenance
    Authorization: Bearer <管理员会话令牌>
    Content-Type: application/json

    {"operation":"affiliate-repair","apply":false}

apply:false 只生成校验报告。确认报告后，把 apply 改为 true。操作具备幂等性，已绑定的邀请关系和已有返利不会重复处理。

目前支持的维护操作如下。

- affiliate-repair 根据唯一历史邀请记录补齐或纠正绑定，同步邀请人现有邀请码，按当前返利比例与每人上限核对已支付订单，只补差额。同额旧订单按支付与返利时间相差一秒内唯一匹配。已按较低比例发放的订单补至当前比例，已发金额达到或超过目标时跳过。遇到曾调整过返利政策的账期，先核对预览金额与当期政策。

响应中的 report.applied 表示是否实际写入。bindings_repaired、code_changes、payouts 和 commission_nano_cny 分别表示绑定数量、邀请码更新数量、返利笔数和返利纳元金额。

rate_bps 是本轮使用的比例。review 逐人列出冲突和待复核原因，包括重复邀请、无法唯一匹配的旧返利、已发给其他人的记录和缺少付款流水的订单。该用户本轮跳过。apply 每次按当前数据重新计算，执行后再预览确认差额为零。

面向用户和管理员的流水查询统一返回简短的补偿说明和流水 UUID。原始补偿幂等键仅用于内部对账。

## 更改全局返佣并保留老用户比例

新版上线后，调用同一个 `POST /admin/maintenance` 接口。用 `existing_before` 指定老用户的注册截止时间，包含截止时刻，支持带时区的 ISO 8601 时间。先预览并核对 `legacy_users`，再用相同的截止时间提交 `apply: true`。

```json
{"operation":"affiliate-grandfather-rates","existing_before":"2027-01-02T18:27:45.970+08:00","apply":false}
```

操作在一次提交中把老用户设为专属 10%，全局改为 5%。系统设置后续可调全局比例，用户管理可修改或清除单个用户的专属比例。结算采用邀请人的有效比例，历史返佣和余额保持原值。此切换可安全重试。

## 约束

- 接口只接受已注册的操作名称，不接受 SQL 文本。
- 每个操作都要在代码中完成校验、幂等判断和持久化。
- 只有应用当前持有主库写入租约时，接口才允许写入。
- 维护失败时返回错误，不重启容器，也不绕过应用状态锁。
- 需要物理数据库迁移时，仍使用版本化 migration，并先在备站验证。
