# 芝加哥单主与地区 HTTPS 入口迁移

美国芝加哥在 `/data/refract` 运行唯一的 Refract 应用，连接当地现有 1Panel PostgreSQL 19 和 Redis 逻辑库 2。现有芝加哥备库作为交接基础，窗口内等最后一次写入复制完成即可。日本和香港只运行反向代理。

| 地址 | 用户的 HTTPS 入口 | 应用 |
| --- | --- | --- |
| `sub.mcii.cc` | 日本橙子，保留现有 DNS 和证书 | 芝加哥 |
| `sub-jp.mcii.cc` | 日本橙子，`92.113.124.35` | 芝加哥 |
| `sub-hk.mcii.cc` | 香港四区，`45.125.12.120` | 芝加哥 |
| `sub-us.mcii.cc` | 美国芝加哥，`130.254.47.81` | 芝加哥本机 |

三个地区域名使用 DNS-only 记录，让浏览器和 API 客户端直达各地区入口。现有 `sub2.mcii.cc`、`sub.mcloli.cn` 继续保留其 CDN 配置，切换时验证实际回源。API 密钥、余额和用量均由芝加哥统一处理。

## 回源配置

- [日本入口模板](../deploy/openresty/refract-japan.conf.example)使用固定地址 `130.254.47.81:443`。日本对外提供 `sub.mcii.cc` 和 `sub-jp.mcii.cc` 的 HTTPS，可用覆盖两个域名的证书或各自的证书。香港复用此模板，改为 `sub-hk.mcii.cc` 和对应证书。两地回源时保留客户端入口的 HTTP Host，TLS 固定用 `sub-us.mcii.cc` 并验证芝加哥证书。
- [芝加哥模板](../deploy/openresty/refract-chicago.conf.example)将 HTTPS 请求转到本机 `127.0.0.1:30415`，Refract 容器内监听 `5173`。模板假定 1Panel 的 OpenResty 可以访问宿主机回环端口，部署前在实际代理运行环境测试。`sub2.mcii.cc` 继续使用单独的 HTTPS 虚拟主机和自己的证书，Cloudflare 回源配置固定到芝加哥。若该入口原先经过其他节点，先确认实际路径再决定是否调整。
- 要用 WireGuard 回源，在芝加哥启用模板里的 `10.233.72.2:8080` 监听，仅允许日本 `10.233.72.1` 访问。在日本把 upstream 地址改为 `10.233.72.2:8080`、`proxy_pass` 改为 `http://refract_chicago` 并删除该 location 的 `proxy_ssl_*` 指令。日本的对外 HTTPS 保持。若 WireGuard 仍由 `refract-ha` 接口承载，保留该接口直到回源迁离。
- 共用 [`refract-proxy.inc`](../deploy/openresty/refract-proxy.inc)，为 SSE 和 WebSocket 保留长连接，避免对已发出的请求做自动重放。芝加哥的直连虚拟主机只信任日本和香港出口 IP 写入的 `X-Real-IP`。Cloudflare 入口使用独立站点并只信任 Cloudflare 的地址段。如果日本也在 CDN 后，由日本先按对应 CDN 的已知源地址解析访客 IP。Refract 只信任实际连接到它的 OpenResty 地址，通过 `REFRACT_TRUSTED_PROXY_IPS` 补充容器桥接地址。
- 各公开 HTTPS 入口包含 [`refract-latency.inc`](../deploy/openresty/refract-latency.inc)。`/_refract/latency` 在收到请求的入口本地返回 `204`，无需 API Key，禁止缓存。若入口前还有 CDN，设置此路径绕过缓存。API 密钥页从用户浏览器请求该路径，从收到的成功样本取中位数。它衡量到入口的 HTTPS 响应时间；芝加哥回源、应用和模型首字耗时另计。

## 窗口前准备

1. 备份两地现有 Compose、OpenResty 配置和环境文件，记录 Japan 正在使用的镜像及 Cloudflare 见证 Worker 的服务名、域名和绑定。确认写入侧是日本、芝加哥的 `refract_from_japan` 正在复制、复制表同步完毕，并核对自增序列和仅存在于文件的数据。保留两端备份及旧配置用于回退。
2. 在芝加哥预拉已验证的版本化镜像。在 `/data/refract` 准备 `.env`，设置 `REFRACT_NODE_NAME=美国芝加哥`、现有管理员密钥、`DATABASE_URL`、指向本地共享 Redis 的 `REDIS_URL`（末尾 `/2`）和镜像版本。用 `docker compose -f docker-compose.yml -f docker-compose.external.yml config --services` 确认只有 `refract`，检查回环端口、`1panel-network` 和 `./data` 挂载。提前配置本机[维护密钥](online-maintenance-api.md#运行中调用-postgresql)。外部数据库连接信息留在两地主机，不提交入库。
3. 准备三地证书和反代并执行 `openresty -t` 或 `nginx -t`。可通过 `curl --resolve sub-us.mcii.cc:443:130.254.47.81 -i https://sub-us.mcii.cc/_refract/latency` 验证芝加哥 TLS 和本地探测路径。确认支付所用的本地运行时及凭据是否可迁移，切换时确保只有一端监听微信。需要重新登录的情况，以管理员扫码和一笔真实收款验证后再启用。日本原入口先保留旧回源。

## 切换顺序

1. 确认两地数据库仍同步。协调两地主机停止旧见证、租约和隔离服务的定时器与在途任务，避免自动修改 DNS 或启动旧容器。保留实际运行配置备查。入口开启现有更新排队规则，最多等 30 秒，超时返回 503。给日本应用发送停止信号并核查正常退出、账本刷盘完成。持续阻止日本旧容器对数据库写入。
2. 核对芝加哥订阅已接收停写前最后提交，确认表复制完成。抽查数据库运行时快照、余额、订单和最新账本。逻辑复制不会同步序列、DDL 或本地文件，按需同步序列值和应用文件，处理该站自己的 Redis 中仍需延续的临时状态。仅在追平后停用芝加哥的 `refract_from_japan`，保留订阅用于窗口内确认或回退。处理复制槽保留的 WAL 前确认备份与回退路径。
3. 用前述 Compose 文件在芝加哥执行 `up -d --no-build --no-deps refract`。先检查本机 `/readyz`，再验芝加哥 HTTPS 路径、模型流式、WebSocket、访客 IP 与请求记账。按需迁移微信运行时，只在芝加哥启用。
4. 将日本 OpenResty 改为芝加哥回源，先做配置检查再平滑重载，清除更新排队标记。优先验收现有 `sub.mcii.cc`、`sub2.mcii.cc`、`sub.mcloli.cn`，再验证三个地区 HTTPS 域名的流式、WebSocket、客户端 IP 和探测。应用只在芝加哥写入。三个地区域名验证通过后，用现有「扩展 API 端点列表」发布给用户。确认旧脚本和定时器已停，核对 Cloudflare 路由及绑定引用后，解绑并删除仅用于旧站点接管的见证 Worker。保留其他 Worker 和代理记录。

芝加哥接收任何新业务写入之前，可以用备份的配置恢复日本本地入口和单一写入。芝加哥产生业务写入以后，回退需先冻结芝加哥并把新增数据核对同步回日本，确认账本和订单完整后再恢复日本写入。
