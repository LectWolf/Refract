# Include inside the shared Refract proxy location. The file is outside any site root.
# Delay requests before they reach the upstream. Never replay a dispatched POST.
access_by_lua_block {
    local function updating()
        local marker = io.open("/www/.refract-rollout", "r")
        if not marker then return false end
        local expires = tonumber(marker:read(20))
        marker:close()
        return expires and expires > ngx.time()
    end
    if not updating() then return end
    local deadline = ngx.now() + 30
    repeat
        ngx.sleep(0.15)
        if not updating() then return end
    until ngx.now() >= deadline
    ngx.status = 503
    ngx.header["Retry-After"] = "2"
    ngx.header["Cache-Control"] = "no-store"
    ngx.header["Content-Type"] = "application/json; charset=utf-8"
    ngx.say([[{"error":{"message":"服务更新中，请稍后重试","type":"service_unavailable"}}]])
    return ngx.exit(ngx.HTTP_OK)
}
