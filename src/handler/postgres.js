(() => {
  RustJX.postgres = () => ({
    async connect() {
      const id = await __dispatch("pg.connect", null);
      let released = false;
      return {
        async query(sql, params = []) {
          if (released) throw new Error("Client already released");
          if (typeof sql !== "string" || !sql.isWellFormed())
            throw new TypeError("Invalid SQL string");
          // Serialize inside the query promise so unsupported values reject
          // this call instead of interrupting the entire host job batch.
          const values = params.map(param => {
            let specialNumber = false;
            const [value] = JSON.parse(JSON.stringify([param], function(key, v) {
              // Rust rejects unpaired surrogates while decoding the entire batch.
              if (!key.isWellFormed() || (typeof v === "string" && !v.isWellFormed()))
                throw new TypeError("Invalid PostgreSQL parameter string");
              if (typeof v === "function" || typeof v === "symbol")
                throw new TypeError("Unsupported PostgreSQL parameter");
              // Date.toJSON runs first and would silently bind an invalid date as NULL.
              if (v === null && this[key] instanceof Date) throw new TypeError("Invalid date");
              if (typeof v === "bigint" || (typeof v === "number" && !Number.isFinite(v))) {
                specialNumber = true;
                return String(v);
              }
              return v;
            }));
            return {value, specialNumber};
          });
          const result = await __dispatch("pg.query", {id,sql,params:values});
          if (result.decodeFailed) {
            const error = new Error("Cannot decode PostgreSQL result. The statement may already have taken effect.");
            error.code = "RUSTJX_RESULT_DECODE";
            error.connectionClosed = !!result.closed;
            throw error;
          }
          if (result.limit) {
            const error = new Error("PostgreSQL result limit exceeded. The statement may already have taken effect.");
            error.code = "RUSTJX_RESULT_LIMIT";
            error.connectionClosed = !!result.closed;
            throw error;
          }
          for (const row of result.rows) {
            for (const name of result.floats) {
              if (typeof row[name] === "string") row[name] = Number(row[name]);
            }
            for (const name of result.dates) {
              const value = row[name];
              if (value != null) row[name] = typeof value === "number" ? new Date(value) : Number(value);
            }
          }
          delete result.floats;
          return result;
        },
        release() {
          if (released) return;
          released = true;
          return __dispatch("pg.release", {id});
        }
      };
    },
    async query(sql, params) {
      const client = await this.connect();
      try { return await client.query(sql, params); }
      finally { await client.release(); }
    },
    async end() {}
  });
})();
