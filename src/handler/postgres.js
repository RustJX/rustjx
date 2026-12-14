(() => {
  RustJX.postgres = () => ({
    async connect() {
      const id = await __dispatch("pg.connect", null);
      let released = false;
      return {
        async query(sql, params = []) {
          if (released) throw new Error("Client already released");
          // Serialize inside the query promise so unsupported values reject
          // this call instead of interrupting the entire host job batch.
          const values = JSON.parse(JSON.stringify(params, (_, value) => {
            if (typeof value === "bigint" ||
                (typeof value === "number" && !Number.isFinite(value))) return String(value);
            return value;
          }));
          const result = await __dispatch("pg.query", {id,sql,params:values});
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
              if (row[name] != null) row[name] = new Date(row[name]);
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
