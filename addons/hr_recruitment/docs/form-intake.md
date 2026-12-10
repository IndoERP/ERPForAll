# Application form intake

A website backend can submit one application through `POST /erp/json/2/hr.applicant/create` using a dedicated company-scoped service key permitted to create applicants and a user with the recruitment intake role. Supply a stable UUID in the `Idempotency-Key` header for each submission and retain it on retries. The selected job must be active, published and open with remaining positions.

Send the candidate's name, job, contact and acquisition fields in `vals_list`. To include a CV, set `cv` to standard padded base64 of a PDF up to 1 MiB. The server takes the company from the job and binds the submitted file to the new applicant within the same transaction. HR can download the original through **Download submitted CV** on the application. Assigned interviewers see their assigned applications; downloading the submitted CV also requires HR field access. Server request-size settings may impose a lower limit.

Keep the key, file and application details on the website backend. Return a generic acknowledgment to the applicant.
