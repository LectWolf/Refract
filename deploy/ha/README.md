# Refract 两机主备验证

验证环境中，日本是首选主站，芝加哥同时运行 PostgreSQL 备库和 pg_auto_failover 监控库。两台数据库使用 PostgreSQL 19，通过 WireGuard 传输 WAL。

这个监控器布局只用于验证数据库接管和回切。日本同时失去监控库和备库时会在隔离超时后停止写入。生产若要在芝加哥整机离线时仍由日本对外服务，写入权协调须独立于芝加哥。

## 使用隔离数据验证

```sh
docker build -t refract-ha-validation:pg19 deploy/ha
sh deploy/ha/validate.sh
docker image rm refract-ha-validation:pg19
```

脚本在独立 Docker 网络内启动三个临时数据库容器。验证日本停止后芝加哥自动晋升、日本重新加入、切回日本，以及两次写入仍可查询。脚本自动清理容器和网络。脚本中的 `trust` 只用于隔离验证。

## 本地节点控制协议

设置 `REFRACT_HA_CONTROL_DIR` 后，应用仅在该目录中的授权未过期、主域名由本站承接、本站持有写入权时接收业务请求。通过容器单独挂载该目录并限制访问权限，避免复制到另一节点。管理员的「允许无备站运行」保存到同一目录内的 `settings.json`。

协调程序须原子更新 `authority.json`。字段为 ISO 8601 时间 `expires_at`，布尔值 `origin_local`、`can_write`、`standby_available`，以及可选的 UUID `resumed_request_id`。缺失、无效或过期的授权会暂停服务。 `can_write` 需要代表协调程序确认的独占写入权，公开 DNS 查询不能作为该字段的依据。

管理员发起恢复时，应用写入 `resume-request.json`，包含 UUID `id` 和 5 分钟后的 `expires_at`。仅创建恢复请求不会让节点开放业务。线上接管后，原日本主库须重新加入当前主库并追平，才可由管理员安排回切。

## Cloudflare 独立心跳

`witness.mjs` 部署为 Cloudflare Worker，绑定 SQLite Durable Object `Witness` 为 `WITNESS`。为 `JAPAN_KEY` 和 `CHICAGO_KEY` 分别设置独立的密钥。日本向 `/japan` 上报，芝加哥向 `/chicago` 上报。两个入口都要求对应的 Bearer 密钥。Worker 用自身时钟记录收报时间，45 秒没有新报告即标记为过期。距离日本最后一次心跳满 5 分钟时才标记接管等待期已满。日本恢复上报会重置等待期，曾经未收到过日本心跳的实例不会标记等待期已满。使用任一节点凭据发出 GET 可查看两地状态。

在每个节点将 `heartbeat.py` 放到 `/data/refract/ha-witness/`，将该节点的密钥存为同目录下的 `key`，并配置 `config.json` 的 `endpoint` 指向对应的 HTTPS 上报地址。目录权限为 `700`，密钥权限为 `600`。安装随附的 systemd 单元后，运行 `systemctl enable --now refract-ha-heartbeat.timer`，用 `systemctl status refract-ha-heartbeat.timer` 和 `journalctl -u refract-ha-heartbeat.service` 检查运行情况。

心跳记录数据库角色、复制连接和本机就绪状态。

## 独立物理复制实例的租约和接管

启用 `HA_ARMED=1` 后，改用 `refract-ha-lease.timer` 上报，两种上报定时器只运行一个。两地 Docker 容器 `refract` 和 `refract-db` 的实时重启策略和 Compose 配置均须设为 `no`。写入节点只通过有租约的服务启动，具备 `standby.signal` 的只读备库可以直接启动。两地均启用 `refract-ha-fence.timer`，它在本机租约到期后撤掉应用授权并关闭应用和可写数据库的 cgroup。systemd、Docker 和 cgroup v2 是这套隔离的运行前提。隔离机制由客体系统执行，机房控制面的硬隔离另行配置。

Cloudflare 租约为 75 秒，本地租约按发出请求时的 Linux 启动时钟最多计 48 秒。日本失联不到五分钟、芝加哥近期没有持续复制，或者日本从未报告过隔离已生效时，芝加哥不会提升。芝加哥取得租约后提升本地 PostgreSQL，重新加载 Refract 状态，检查 PostgreSQL 和 Redis。随后调用 Cloudflare 修改指定的 `sub.mcii.cc` A 记录。应用收到新入口归属后才开放业务。`DNS_TOKEN`、`DNS_ZONE`、`DNS_RECORD`、`JAPAN_IP` 和 `CHICAGO_IP` 为 Worker 绑定，DNS 令牌仅保存在密钥绑定中。

`managed.json` 用于启动本地隔离，内容为 `node`（`japan` 或 `chicago`）和 `standby_signal`（对应主机上 PostgreSQL `standby.signal` 的绝对路径）。安装时须先在 Cloudflare 验证当前 Japan 租约，并确认本地新租约已写入 `/run/refract-ha/lease`，再放置 `managed.json`。选择自动接管后，租约服务失联足够久也会暂停写入。现用 PostgreSQL 异步复制，故障时未传输的事务可能丢失。部署期间保持租约服务运行，应用停止期间仍会收到节点心跳。

## 主站数据库维护

### 运行中调用 PostgreSQL

两台服务器各自通过 SSH 设置本机密钥。现有 Compose 已将 `/data/refract/ha` 挂载到容器的 `/app/ha`。以下命令在 SSH 的 root 会话中执行，已有密钥会保留。

```sh
cd /data/refract/ha
if [ ! -e maintenance.token ]; then
  (umask 077; set -C; openssl rand -hex 32 > maintenance.token)
fi
chown root:10001 maintenance.token
chmod 0640 maintenance.token
```

支持此功能的 Refract 在启动时读取密钥，监听容器内的 `127.0.0.1:5174`。通过 SSH 进入当前写入主站后，用 `docker exec` 调用。该端口无需发布，也无需在反代中配置。非 HA 实例可指定 `REFRACT_MAINTENANCE_TOKEN_FILE`。

`POST /v1/postgresql/sql` 接收 `{"sql":"..."}`，使用 Refract 配置的 PostgreSQL 账号在独立连接执行 SQL。支持多条语句，不按关键字或表名筛选。执行权限由 PostgreSQL 账号的授权决定。可以按操作需要自行在 SQL 中写 `BEGIN` 和 `COMMIT`。

```sh
docker exec -i refract sh -c '
  curl -fsSN --header "Content-Type: application/json" --header @/dev/fd/3 \
    --data-binary @- http://127.0.0.1:5174/v1/postgresql/sql 3<<EOF
Authorization: Bearer $(cat /app/ha/maintenance.token)
EOF
' <<'JSON'
{"sql":"SELECT current_database(), current_user; SELECT count(*) FROM request_logs WHERE created_at >= now() - interval '10 minutes';"}
JSON
```

结果逐行返回 NDJSON。`row` 含列信息及文本形式的 PostgreSQL 值，SQL NULL 返回 JSON null。`statement` 给出受影响的行数。脚本执行成功时最后一行是 `done`，执行失败时是含 SQLSTATE 的 `error`。自动化应读取结束帧来判断执行结果。

对 PostgreSQL 直接查询的表，更新提交后即可读到新数据。应用内存持有的状态需要同步更新，例如 `runtime_v1` 中的补偿账本会由运行中的应用定期写回。已有运行中操作可用于保持内存和 PostgreSQL 一致。

### 运行中修改补偿说明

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
Authorization: Bearer $(cat /app/ha/maintenance.token)
EOF
' < notes.json
```

接口校验整批记录后保存，并返回 `updated_ids`。重试已完成的批次会返回空列表。原说明冲突时返回 HTTP 409，待命站或正在排空的主站返回 HTTP 503。账单金额、余额和入账时间照常保留。

### 需要重载应用的数据库维护

需要让应用重新加载数据库数据时，在持有写入租约的主站执行已核对的 SQL。两地的租约代理应使用同版本脚本。

```sh
python3 /data/refract/ha-witness/lease_agent.py maintain-db /path/to/repair.sql
```

维护期间应用会短暂停止接收请求。默认等待 30 秒排空现有请求。超过时限，Docker 会强制停止应用，维护命令会跳过 SQL。psql 在单个事务中执行 SQL 文件。文件应只包含 SQL 语句，由维护命令负责提交或回滚。

维护期间租约和数据库复制继续运行。应用正常退出且本站仍持有租约后才执行 SQL。SQL 成功或失败都会释放维护锁，由租约代理恢复应用，维护命令随后检查本机 `/readyz`。

## 应用更新

在 1Panel 的共享 Refract 代理 location 中载入 deploy/openresty/refract-rollout.inc，确认已挂载 /opt/1panel/www 到 /www。上线前先检查配置并验证仅网关入口应用排队规则。既有连接从停止信号开始最多等待 30 秒，然后继续替换。新请求在代理转发前最多等 30 秒，超时返回 503 和 Retry-After。该时间上限针对各自等待阶段，镜像下载在停止服务之前完成。

在持有本地入口和写入权的主站，使用 lease_agent.py 的 rollout 子命令，参数为完整的版本化 GHCR 镜像名。脚本校验容器名、存储地址和挂载，预拉镜像，再用同一服务重新创建容器并等待 /readyz。就绪失败且租约仍有效时尝试恢复原镜像。数据库变更须先确认前后版本兼容。主站更新和停机维护共用部署锁，续租进程独立运行。备站更新须保留原来的待命状态。

## 生产接入条件

- 独立实例使用 physical 模式。复用 1Panel 实例时采用 logical 模式，配置和限制见 [共享存储迁移](../../docs/ha-storage-migration.md)。该模式仅隔离应用，接管只停 Refract 专属订阅。
- 两台节点可以复用现有 Redis。Refract 固定使用 Redis 逻辑库 2，其他业务使用自己的逻辑库或 key 前缀。REDIS_URL 必须显式包含 /2。
- 通过 `/readyz` 检查本地数据库是否可写以及 Redis 是否可用。入口仍需检查当前站点已启用。就绪探测只决定流量去向。
- Refract 更新期间保留数据库角色和租约代理，避免应用重启触发交接。
- 自动接管从日本到芝加哥。发生接管后，将日本从当前主库重新建为备库，再安排回切。不要直接启动旧的日本可写库或仅靠修改 DNS 回切。
- `REFRACT_NODE_NAME` 分别设为 `日本橙子` 和 `美国芝加哥`。这个名称由本机配置提供，显示在管理员系统设置。
