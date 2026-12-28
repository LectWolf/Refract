# Include in the HTTPS status virtual host. It uses the direct peer address.
location = /connection.json {
    access_log off;
    expires -1;
    default_type application/json;
    content_by_lua_block {
        local response = { ip = ngx.var.remote_addr }
        local ok, mmdb = pcall(require, "resty.maxminddb")
        if ok then
            local lookup_ok, result = pcall(function()
                if not package.loaded.mcii_status_geo_initialized then
                    mmdb.init({ mcii_status = "/usr/local/openresty/1pwaf/data/geo/GeoIP.mmdb" })
                    package.loaded.mcii_status_geo_initialized = true
                end
                return mmdb.lookup("mcii_status", response.ip)
            end)
            if lookup_ok and type(result) == "table" then
                local country = result.country or {}
                local province = result.province or {}
                local country_name = country.zh or country.en
                local province_name = province.zh or province.en
                if country_name and country_name ~= "" then
                    response.region = country_name
                    if province_name and province_name ~= "" and province_name ~= country_name then
                        response.region = country_name .. " · " .. province_name
                    end
                end
            end
        end
        ngx.say(require("cjson.safe").encode(response))
    }
}
